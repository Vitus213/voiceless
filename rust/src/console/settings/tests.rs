//! Settings HTTP replies, masking and concurrent CLI edits.

use super::*;
use crate::config::AppConfig;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// A comment to keep, a secret to keep out of every answer, and a `[local]`
/// section with two fields to edit.
const SEED: &str = concat!(
    "# my settings\n[cloud]\napi_key = \"sk-stored\" # keep me\n\n",
    "[local]\nprovider = \"cpu\" # device\nnum_threads = 4\n",
);

struct Fixture {
    config: PathBuf,
    root: tempfile::TempDir,
}

/// A `config.toml` holding `text`, 0600, in a temp dir of its own.
fn fixture(text: &str) -> Fixture {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("config.toml");
    write(&config, text);
    Fixture { config, root }
}

/// Replace the file the way a file editor does: no lock, no validation.
fn write(config: &Path, text: &str) {
    fs::write(config, text).unwrap();
    #[cfg(unix)]
    fs::set_permissions(config, PermissionsExt::from_mode(0o600)).unwrap();
}

/// A console over the fixture, as `serve_listener` builds one without a
/// daemon.
fn console(fixture: &Fixture) -> Arc<ConsoleState> {
    let store = fixture.root.path().join("history.sqlite3");
    Arc::new(ConsoleState {
        daemon: None,
        store: Arc::new(crate::history::HistoryStore::open(store).unwrap()),
        config_path: fixture.config.clone(),
        token: String::new(),
        port: 0,
        installs: crate::console::library::Installs::default(),
        gpu: Default::default(),
    })
}

/// Status and JSON body of a handler's reply, its error included.
async fn respond(response: Result<Response, ApiError>) -> (StatusCode, Value) {
    let response = response.unwrap_or_else(|error| error.into_response());
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

/// `PUT /api/config` with `body`.
async fn put(state: &Arc<ConsoleState>, body: Value) -> (StatusCode, Value) {
    respond(put_config(State(state.clone()), Json(body)).await).await
}

/// What `GET /api/config` answers.
async fn get(state: &Arc<ConsoleState>) -> Value {
    let (status, value) = respond(
        get_config(
            State(state.clone()),
            Query(ConfigQuery::default()),
            HeaderMap::new(),
        )
        .await,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    value
}

#[tokio::test]
async fn get_config_keeps_its_shape_and_adds_the_revision() {
    let fixture = fixture(SEED);
    let state = console(&fixture);

    let config = get(&state).await;

    let mut plain = config.clone();
    let revision = plain.as_object_mut().unwrap().remove("revision").unwrap();
    let expected = masked(serde_json::to_value(AppConfig::load(&fixture.config).unwrap()).unwrap());
    assert_eq!(
        plain, expected,
        "everything but `revision` is the old answer"
    );
    assert_eq!(
        get(&state).await["revision"],
        revision,
        "same file, same revision"
    );
    write(&fixture.config, &format!("# a note\n{SEED}"));
    assert_ne!(
        get(&state).await["revision"],
        revision,
        "a comment is a change too"
    );
}

#[tokio::test]
async fn a_field_update_answers_the_new_revision_and_config() {
    let fixture = fixture(SEED);
    let state = console(&fixture);
    let revision = get(&state).await["revision"].as_str().unwrap().to_owned();
    let body = json!({ "revision": revision, "fields": { "local.num_threads": 8 } });

    let (status, saved) = put(&state, body).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(saved["ok"], true);
    assert_eq!(saved["restart_engine"], true);
    let reloaded = get(&state).await;
    assert_eq!(saved["revision"], reloaded["revision"]);
    let mut plain = reloaded;
    plain.as_object_mut().unwrap().remove("revision");
    assert_eq!(
        saved["config"], plain,
        "the answer is the next GET, without a round trip"
    );
}

#[tokio::test]
async fn an_update_without_fields_answers_the_current_state_and_writes_nothing() {
    let fixture = fixture(SEED);
    let state = console(&fixture);
    let before = get(&state).await;

    let (status, answer) = put(&state, json!({ "revision": "stale", "fields": {} })).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer["restart_engine"], false);
    assert_eq!(answer["revision"], before["revision"]);
    assert_eq!(fs::read_to_string(&fixture.config).unwrap(), SEED);
}

#[tokio::test]
async fn a_conflict_answers_409_with_the_paths_and_the_current_config() {
    let fixture = fixture(SEED);
    let state = console(&fixture);
    let revision = get(&state).await["revision"].as_str().unwrap().to_owned();
    let device = json!({ "revision": revision, "fields": { "local.provider": "vulkan" } });
    assert_eq!(put(&state, device).await.0, StatusCode::OK);

    let again = json!({ "revision": revision, "fields": { "local.provider": "cuda" } });
    let (status, answer) = put(&state, again).await;

    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(answer["conflicts"], json!(["local.provider"]));
    assert_eq!(answer["config"]["local"]["provider"], "vulkan");
    assert_eq!(answer["revision"], get(&state).await["revision"]);
    let message = answer["error"].as_str().unwrap();
    assert!(
        message.contains("local.provider") && !message.contains("vulkan"),
        "{message}"
    );
    let text = fs::read_to_string(&fixture.config).unwrap();
    assert!(text.contains("\"vulkan\""), "{text}");
}

#[tokio::test]
async fn a_secret_replaced_by_another_writer_conflicts_and_stays_out_of_the_answer() {
    let fixture = fixture(SEED);
    let state = console(&fixture);
    let revision = get(&state).await["revision"].as_str().unwrap().to_owned();
    let first = json!({ "revision": revision, "fields": { "cloud.api_key": "sk-first" } });
    assert_eq!(put(&state, first).await.0, StatusCode::OK);

    let second = json!({ "revision": revision, "fields": { "cloud.api_key": "sk-second" } });
    let (status, answer) = put(&state, second).await;

    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(answer["conflicts"], json!(["cloud.api_key"]));
    assert_eq!(answer["config"]["cloud"]["api_key"], "");
    assert_eq!(answer["config"]["cloud"]["has_api_key"], true);
    let answer = answer.to_string();
    for secret in ["sk-stored", "sk-first", "sk-second"] {
        assert!(!answer.contains(secret), "{answer}");
    }
    let text = fs::read_to_string(&fixture.config).unwrap();
    assert!(
        text.contains("sk-first") && !text.contains("sk-second"),
        "{text}"
    );
}

#[tokio::test]
async fn stale_edits_after_cli_patch_ignore_blank_secrets_and_reject_the_whole_conflicting_edit() {
    let fixture = fixture(SEED);
    let state = console(&fixture);
    let revision = get(&state).await["revision"].take();
    crate::config::patch(
        &fixture.config,
        &json!({"cloud": {"api_key": "sk-cli"}, "local": {"num_threads": 8}}),
    )
    .unwrap();

    let (status, answer) = put(
        &state,
        json!({"revision": revision, "fields": {
            "cloud.api_key": "", "local.num_threads": 3, "local.provider": "vulkan"
        }}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(answer["conflicts"], json!(["local.num_threads"]));
    assert!(!answer.to_string().contains("sk-cli"));
    let saved = AppConfig::load(&fixture.config).unwrap();
    assert_eq!(saved.local.provider.as_deref(), Some("cpu"));
    assert_eq!(saved.local.num_threads, 8);
    assert_eq!(saved.cloud.api_key, "sk-cli");
}

#[tokio::test]
async fn put_without_a_revision_keeps_the_last_writer_wins_contract() {
    let fixture = fixture(SEED);
    let state = console(&fixture);
    let patch = json!({
        "cloud": { "api_key": "", "has_api_key": true },
        "text": { "hotwords": ["张三丰"], "replacements": [{"from": "a", "to": "b"}] },
    });

    let (status, answer) = put(&state, patch).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer, json!({ "ok": true, "restart_engine": true }));
    let text = fs::read_to_string(&fixture.config).unwrap();
    for kept in [
        "# my settings",
        "# keep me",
        "sk-stored",
        "[[text.replacements]]",
    ] {
        assert!(text.contains(kept), "{text}");
    }

    // Nothing to set: the file is left alone.
    write(&fixture.config, "# untouched\n");
    let patch = json!({ "cloud": { "api_key": "", "has_api_key": true } });
    let (status, answer) = put(&state, patch).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer, json!({ "ok": true, "restart_engine": false }));
    let text = fs::read_to_string(&fixture.config).unwrap();
    assert_eq!(text, "# untouched\n");
}

#[tokio::test]
async fn invalid_updates_are_400_and_leave_the_file_alone() {
    let fixture = fixture(SEED);
    let state = console(&fixture);
    let revision = get(&state).await["revision"].as_str().unwrap().to_owned();
    for body in [
        json!({ "revision": revision, "fields": { "local.provider": "rocm" } }),
        json!({ "revision": revision, "fields": { "local.gpu": "vulkan" } }),
        json!({ "revision": revision, "fields": { "local.provider.extra": "x" } }),
        json!({ "revision": "", "fields": {} }),
        json!({ "revision": revision, "fields": {}, "local": { "num_threads": 8 } }),
        json!({ "local": { "provider": "rocm" } }),
        json!(null),
    ] {
        let (status, answer) = put(&state, body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
        assert!(answer["error"].is_string(), "{answer}");
        assert_eq!(fs::read_to_string(&fixture.config).unwrap(), SEED);
    }
}

#[tokio::test]
async fn saving_the_prompt_shares_the_locked_writer() {
    let fixture = fixture(SEED);
    let state = console(&fixture);
    let body = json!({ "prompt": "整理：{text}" });

    assert_eq!(
        save_prompt(State(state.clone()), Json(body))
            .await
            .unwrap()
            .0["ok"],
        true
    );

    let prompt = get_prompt(State(state.clone())).await.unwrap().0;
    assert_eq!(prompt["prompt"], "整理：{text}");
    let text = fs::read_to_string(&fixture.config).unwrap();
    assert!(
        text.contains("# keep me") && text.contains("sk-stored"),
        "{text}"
    );
}
