//! Contract tests for the web console (`docs/console-api.md`) served
//! without a daemon (`voiceless history serve`): loopback Host and token
//! checks, history and audio endpoints, comment-preserving config edits
//! with write-only secrets, text preview, modes, correction suggestions,
//! and the live endpoints answering 503.
//!
//! Fixture (`start`): a temp dir with a `config.toml` (one comment, one
//! secret with a trailing comment, one hotword), a 1 068-byte synthetic WAV
//! and a history database holding one record that points at it;
//! `console::serve_listener` is spawned on an ephemeral loopback port with
//! `daemon = None` and the fixed token `TOKEN`. Requests are blocking
//! `ureq` calls, hence the multi-thread runtime on every test. Modes are
//! written under a process-wide `XDG_CONFIG_HOME` temp dir so no test
//! touches the real `modes.json`. The daemon-backed endpoints (session
//! control, events, reload, re-transcription, benchmark) are not covered
//! here; only their 503 fallback is.

use std::path::PathBuf;

use serde_json::{json, Value};
use tempfile::tempdir;
use tokio::net::TcpListener;
use voiceless::capture::wav_header;
use voiceless::coordinator::HistoryEntry;
use voiceless::history::HistoryStore;

/// Token handed to `serve_listener` instead of a random one.
const TOKEN: &str = "test-token";

/// One running console: its base URL, the config file it edits, the id of
/// the seeded record, and the temp dir kept alive for the test's duration.
struct Fixture {
    base: String,
    config_path: PathBuf,
    record_id: String,
    _root: tempfile::TempDir,
}

/// A 16 kHz mono PCM16 WAV of 512 ramp samples (44-byte header + 1 024
/// bytes of PCM = 1 068 bytes, the length the Range test asserts).
fn wav_bytes() -> Vec<u8> {
    let pcm: Vec<u8> = (0..512_u32)
        .flat_map(|i| (i as i16).to_le_bytes())
        .collect();
    let mut bytes = wav_header(pcm.len() as u64, 16_000).to_vec();
    bytes.extend_from_slice(&pcm);
    bytes
}

/// Build the fixture and spawn the server without a daemon; the task is
/// dropped with the runtime at the end of the test.
async fn start() -> Fixture {
    // Modes live under XDG_CONFIG_HOME: one scratch dir for the whole
    // binary, set once, so parallel tests never race on the variable.
    static XDG: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
    let xdg = XDG.get_or_init(|| tempdir().unwrap());
    if std::env::var_os("XDG_CONFIG_HOME").as_deref() != Some(xdg.path().as_os_str()) {
        std::env::set_var("XDG_CONFIG_HOME", xdg.path());
    }
    let root = tempdir().unwrap();
    let store_path = root.path().join("history.sqlite3");
    let config_path = root.path().join("config.toml");
    std::fs::write(
        &config_path,
        "# my settings\n[cloud]\napi_key = \"sk-secret\" # keep me\n\n[text]\nhotwords = [\"张三丰\"]\n",
    )
    .unwrap();
    std::fs::set_permissions(
        &config_path,
        std::os::unix::fs::PermissionsExt::from_mode(0o600),
    )
    .unwrap();
    let audio_path = root.path().join("sample.wav");
    std::fs::write(&audio_path, wav_bytes()).unwrap();
    let record = HistoryStore::open(store_path.clone())
        .unwrap()
        .insert(
            &HistoryEntry {
                raw_text: "我去找张三峰".to_owned(),
                processed_text: None,
                final_text: "我去找张三峰".to_owned(),
                processing_mode: "quick".to_owned(),
                status: "completed".to_owned(),
                backend: "local-offline".to_owned(),
                model: None,
                duration_seconds: Some(0.016),
                audio_path: Some(audio_path.display().to_string()),
            },
            "local-offline",
        )
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(voiceless::console::serve_listener(
        listener,
        None,
        store_path,
        config_path.clone(),
        TOKEN.to_owned(),
    ));
    Fixture {
        base: format!("http://127.0.0.1:{port}"),
        config_path,
        record_id: record.id,
        _root: root,
    }
}

/// HTTP status of a `ureq` result, treating 4xx/5xx as a status rather
/// than an error; panics on transport failures.
fn status(result: Result<ureq::Response, ureq::Error>) -> u16 {
    match result {
        Ok(response) => response.status(),
        Err(ureq::Error::Status(code, _)) => code,
        Err(error) => panic!("transport error: {error}"),
    }
}

/// Authenticated GET expecting 2xx JSON.
fn get(fixture: &Fixture, path: &str) -> Value {
    ureq::get(&format!("{}{path}", fixture.base))
        .set("X-Voiceless-Token", TOKEN)
        .call()
        .unwrap_or_else(|error| panic!("GET {path}: {error}"))
        .into_string()
        .map(|body| serde_json::from_str(&body).unwrap())
        .unwrap()
}

/// Authenticated JSON request (no `Origin`, so the same-origin check does
/// not apply); `Err((status, body))` for non-2xx so tests can assert the
/// `{"error"}` payload.
fn send(fixture: &Fixture, method: &str, path: &str, body: Value) -> Result<Value, (u16, Value)> {
    let json = |response: ureq::Response| -> Value {
        serde_json::from_str(&response.into_string().unwrap()).unwrap()
    };
    match ureq::request(method, &format!("{}{path}", fixture.base))
        .set("X-Voiceless-Token", TOKEN)
        .set("Content-Type", "application/json")
        .send_string(&body.to_string())
    {
        Ok(response) => Ok(json(response)),
        Err(ureq::Error::Status(code, response)) => Err((code, json(response))),
        Err(error) => panic!("transport error: {error}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn review_edits_preserve_request_order_and_reject_partial_saves() {
    let fixture = start().await;
    let id = "abcdef01-2345-6789-abcd-ef0123456789";
    let dir = fixture._root.path().join("meetings").join(id);
    std::fs::create_dir_all(&dir).unwrap();
    let journal = json!({
        "version":1, "id":id, "state":"completed", "pid":1, "started_at":"2026-01-01T00:00:00Z",
        "tracks":[{"kind":"microphone","node":"mic","label":"Mic","status":"finalized","committed_bytes":4}]
    });
    std::fs::write(dir.join("meeting.json"), journal.to_string()).unwrap();
    let paragraphs: Vec<_> = ["first", "last"].map(|s| json!({"id":s,"track":"microphone","start":0,"end":1,"text":s,"original":s,"speaker_source":"unknown"})).into();
    let original = json!({"meeting_id":id,"revision":1,"title":"Draft","sources":[],"paragraphs":paragraphs,"highlights":null});
    std::fs::write(dir.join("review.json"), original.to_string()).unwrap();
    let path = format!("/api/meetings/{id}/review");
    let edit = |target| {
        json!({"action":"edit","revision":1,"title":"Edited","paragraphs":[
            {"id":"last","text":"interim","confirm_speaker":true,"speaker":"Robin"},
            {"id":target,"text":"opening","confirm_speaker":false},
            {"id":"last","text":"closing","confirm_speaker":false}
        ]})
    };
    assert_eq!(
        send(&fixture, "POST", &path, edit("unknown"))
            .unwrap_err()
            .0,
        400
    );
    let unchanged = get(&fixture, &path);
    assert_eq!(unchanged["review"]["revision"], 1);
    assert_eq!(unchanged["review"]["paragraphs"][1]["text"], "last");
    let saved = send(&fixture, "POST", &path, edit("first")).unwrap();
    assert_eq!(saved["revision"], 2);
    assert_eq!(saved["paragraphs"][0]["text"], "opening");
    assert_eq!(saved["paragraphs"][1]["text"], "closing");
    assert_eq!(saved["paragraphs"][1]["speaker"], "Robin");
    assert_eq!(get(&fixture, &path)["review"], saved);
    assert_eq!(
        send(&fixture, "POST", &path, edit("first")).unwrap_err().0,
        409
    );
}
async fn web_at(port: u16) -> std::process::Output {
    let root = tempdir().unwrap();
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        tokio::process::Command::new(env!("CARGO_BIN_EXE_voiceless"))
            .args(["web", "--no-open", "--port"])
            .arg(port.to_string())
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .env("XDG_DATA_HOME", root.path().join("data"))
            .kill_on_drop(true)
            .output(),
    )
    .await
    .expect("web must exit when the port is already occupied")
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn web_reuses_an_existing_console() {
    let fixture = start().await;
    let port = fixture.base.rsplit_once(':').unwrap().1.parse().unwrap();
    let output = web_at(port).await;
    assert!(output.status.success(), "{:?}", output);
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        format!("Voiceless console: {}/", fixture.base)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn web_does_not_open_another_local_service() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = axum::Router::new().route(
        "/",
        axum::routing::get(|| async {
            axum::response::Html(
                r#"<meta name="voiceless-token" content="cached-page">Another service"#,
            )
        }),
    );
    tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });
    let output = web_at(port).await;
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(
        error.contains("did not serve a Voiceless console"),
        "{error}"
    );
}

#[tokio::test]
async fn the_console_rejects_a_non_loopback_listener() {
    let root = tempdir().unwrap();
    let listener = TcpListener::bind("0.0.0.0:0").await.unwrap();
    let result = voiceless::console::serve_listener(
        listener,
        None,
        root.path().join("history.sqlite3"),
        root.path().join("config.toml"),
        TOKEN.to_owned(),
    )
    .await;
    assert!(result.unwrap_err().contains("requires a loopback address"));
}

/// The served page carries the token in its meta tag with the placeholder
/// gone; `/app.js` needs no token; `/api/*` is 403 without a token or with
/// a wrong `?token=`, and 200 with the right one in the query string.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn page_embeds_the_token_and_api_requires_it() {
    let fixture = start().await;
    let page = ureq::get(&fixture.base)
        .call()
        .unwrap()
        .into_string()
        .unwrap();
    assert!(page.contains(&format!("content=\"{TOKEN}\"")), "token meta");
    assert!(!page.contains("{{VOICELESS_TOKEN}}"));
    assert_eq!(
        status(ureq::get(&format!("{}/app.js", fixture.base)).call()),
        200
    );
    assert_eq!(
        status(ureq::get(&format!("{}/api/totals", fixture.base)).call()),
        403
    );
    assert_eq!(
        status(ureq::get(&format!("{}/api/totals?token=wrong", fixture.base)).call()),
        403
    );
    assert_eq!(
        status(ureq::get(&format!("{}/api/totals?token={TOKEN}", fixture.base)).call()),
        200
    );
}

/// A non-loopback `Host` is 421 even with a valid token; a POST with a
/// valid token but a foreign `Origin` is 403.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn foreign_host_and_cross_origin_writes_are_rejected() {
    let fixture = start().await;
    // DNS rebinding: a non-loopback Host never reaches a handler.
    let rebound = ureq::get(&format!("{}/api/totals", fixture.base))
        .set("Host", "evil.example:80")
        .set("X-Voiceless-Token", TOKEN)
        .call();
    assert_eq!(status(rebound), 421);
    let cross = ureq::post(&format!("{}/api/prompt", fixture.base))
        .set("X-Voiceless-Token", TOKEN)
        .set("Origin", "https://evil.example")
        .set("Content-Type", "application/json")
        .send_string(&json!({"prompt": "pwned"}).to_string());
    assert_eq!(status(cross), 403);
}

/// The seeded record is listed with `has_audio`, totals count it, a byte
/// range on its WAV answers 206 with the right `Content-Range`, and
/// deleting the record brings totals to zero.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn history_records_audio_and_delete() {
    let fixture = start().await;
    let records = get(&fixture, "/api/records?limit=10");
    let record = &records["records"][0];
    assert_eq!(record["id"], fixture.record_id);
    assert_eq!(record["has_audio"], true);
    assert_eq!(get(&fixture, "/api/totals")["records"], 1);

    let audio = ureq::get(&format!(
        "{}/api/audio/{}?token={TOKEN}",
        fixture.base, fixture.record_id
    ))
    .set("Range", "bytes=0-43")
    .call()
    .unwrap();
    assert_eq!(audio.status(), 206);
    assert_eq!(audio.header("Content-Range"), Some("bytes 0-43/1068"));
    let reversed = ureq::get(&format!(
        "{}/api/audio/{}?token={TOKEN}",
        fixture.base, fixture.record_id
    ))
    .set("Range", "bytes=50-10")
    .call();
    assert_eq!(
        status(reversed),
        416,
        "a reversed range is unsatisfiable, not a panic"
    );

    send(
        &fixture,
        "DELETE",
        &format!("/api/records/{}", fixture.record_id),
        json!(null),
    )
    .unwrap();
    assert_eq!(get(&fixture, "/api/totals")["records"], 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn file_model_read_returns_only_the_validated_cloud_model() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = start().await;
    let url = format!("{}/api/config?cloud_model_only=true", fixture.base);
    let request = || ureq::get(&url).set("X-Voiceless-Token", TOKEN);
    assert_eq!(status(ureq::get(&url).call()), 403);
    let expected = get(&fixture, "/api/config")["cloud"]["model"].clone();
    let response = request().call().unwrap();
    assert_eq!(response.header("Cache-Control"), Some("private, no-store"));
    let body: Value = serde_json::from_reader(response.into_reader()).unwrap();
    assert_eq!(body, json!({"cloud":{"model":expected}}));
    std::fs::set_permissions(&fixture.config_path, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(status(request().call()), 500);
    std::fs::set_permissions(&fixture.config_path, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::write(
        &fixture.config_path,
        "[asr]\nstreaming_backend = 'invalid'\n",
    )
    .unwrap();
    assert_eq!(status(request().call()), 500);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn config_revalidation_follows_file_edits_and_errors() {
    let fixture = start().await;
    let request =
        || ureq::get(&format!("{}/api/config", fixture.base)).set("X-Voiceless-Token", TOKEN);
    let original = get(&fixture, "/api/config");
    let tag = original["revision"].to_string();
    for condition in [&tag, &format!("\"old\", W/{tag}"), "*"] {
        let response = request().set("If-None-Match", condition).call().unwrap();
        assert_eq!(response.status(), 304);
        assert_eq!(response.header("ETag"), Some(tag.as_str()));
        assert_eq!(response.header("Cache-Control"), Some("private, no-store"));
        assert!(response.into_string().unwrap().is_empty());
    }
    let saved = send(
        &fixture,
        "PUT",
        "/api/config",
        json!({"revision":original["revision"],"fields":{"local.num_threads":6}}),
    )
    .unwrap();
    assert_eq!(saved["config"]["local"]["num_threads"], 6);
    std::fs::write(&fixture.config_path, "[local]\nnum_threads = 7\n").unwrap();
    let updated = request().set("If-None-Match", &tag).call().unwrap();
    assert_eq!(updated.status(), 200);
    let next = updated.header("ETag").unwrap().to_owned();
    let config: Value = serde_json::from_str(&updated.into_string().unwrap()).unwrap();
    assert_ne!(next, tag);
    assert_eq!(next, config["revision"].to_string());
    assert_eq!(config["local"]["num_threads"], 7);
    assert_eq!(config["cloud"]["api_key"], "");
    std::fs::write(&fixture.config_path, "[invalid").unwrap();
    assert!(status(request().set("If-None-Match", "*").call()) >= 400);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn history_previews_bound_text_but_keep_search_details_and_exports_complete() {
    let fixture = start().await;
    let store = HistoryStore::open(fixture._root.path().join("history.sqlite3")).unwrap();
    let prefix = "语".repeat(241);
    let text = format!("{prefix} finalneedle");
    for _ in 0..2 {
        store
            .insert(
                &HistoryEntry {
                    raw_text: "rawneedle".into(),
                    processed_text: Some("processed".into()),
                    final_text: text.clone(),
                    processing_mode: "quick".into(),
                    status: "completed".into(),
                    backend: "local-offline".into(),
                    model: None,
                    duration_seconds: None,
                    audio_path: None,
                },
                "local-offline",
            )
            .unwrap();
    }
    let regular = get(&fixture, "/api/records?limit=1&q=finalneedle");
    let recent = get(&fixture, "/api/records?limit=1&recent=true&q=finalneedle");
    assert_eq!(recent["next_cursor"], regular["next_cursor"]);
    let result = &recent["records"][0];
    assert_eq!(result["final_text"], text);
    for key in [
        "id",
        "created_at",
        "duration_seconds",
        "processing_mode",
        "character_count",
        "asr_provider",
    ] {
        assert_eq!(result.get(key), regular["records"][0].get(key), "{key}");
    }
    for key in [
        "raw_text",
        "processed_text",
        "app_id",
        "audio_path",
        "has_audio",
    ] {
        assert!(result.get(key).is_none(), "unexpected {key}");
    }
    let preview = get(&fixture, "/api/records?limit=1&preview=true&q=finalneedle");
    let row = &preview["records"][0];
    assert_eq!(row["preview"], prefix);
    assert_eq!(row["has_audio"], false);
    for key in ["processing_mode", "app_id", "asr_provider"] {
        assert_eq!(row.get(key), regular["records"][0].get(key), "{key}");
    }
    for key in ["raw_text", "processed_text", "final_text", "audio_path"] {
        assert!(row.get(key).is_none(), "unexpected {key}");
    }
    assert_eq!(preview["next_cursor"], regular["next_cursor"]);
    assert_eq!(
        get(
            &fixture,
            "/api/records?limit=1&recent=true&preview=true&q=finalneedle"
        ),
        preview
    );
    let cursor = preview["next_cursor"].as_str().unwrap();
    let older = get(
        &fixture,
        &format!("/api/records?limit=1&preview=true&q=finalneedle&cursor={cursor}"),
    );
    assert_ne!(older["records"][0]["id"], row["id"]);
    assert_eq!(older["records"][0]["preview"], prefix);
    let matches = get(&fixture, "/api/records?preview=true&q=rawneedle");
    assert_eq!(matches["records"].as_array().unwrap().len(), 2);
    let id = row["id"].as_str().unwrap();
    let detail = get(
        &fixture,
        &format!("/api/records/{id}/revisions?include_record=true"),
    );
    assert_eq!(detail["record"], regular["records"][0]);
    assert_eq!(detail["revisions"], json!([]));
    let exported = send(
        &fixture,
        "POST",
        "/api/history/export",
        json!({"format":"json","ids":[id]}),
    )
    .unwrap();
    assert_eq!(exported[0]["final_text"], text);
    assert_eq!(exported[0]["raw_text"], "rawneedle");
    assert_eq!(exported[0]["processed_text"], "processed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn selected_exports_intersect_filters_and_never_expand_an_empty_selection() {
    let fixture = start().await;
    let records = get(
        &fixture,
        &format!("/api/records?token={TOKEN}&mode=quick&limit=1"),
    );
    assert_eq!(records["records"][0]["id"], fixture.record_id);
    let export = |ids: Value, mode: &str| {
        send(
            &fixture,
            "POST",
            "/api/history/export",
            json!({
                "format": "json", "ids": ids, "filter": {"mode": mode}
            }),
        )
        .unwrap()
    };
    let ids = json!([fixture.record_id, fixture.record_id, "missing"]);
    let selected = export(ids.clone(), "quick");
    assert_eq!(selected.as_array().unwrap().len(), 1);
    assert_eq!(selected[0]["final_text"], "我去找张三峰");
    assert_eq!(export(ids, "other"), json!([]));
    assert_eq!(export(json!([]), "quick"), json!([]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recording_access_is_independent_of_damaged_transcript_text() {
    let fixture = start().await;
    let db = rusqlite::Connection::open(fixture._root.path().join("history.sqlite3")).unwrap();
    db.execute(
        "UPDATE recognition_history SET raw_text = CAST(x'ff' AS TEXT)",
        [],
    )
    .unwrap();
    let request =
        |path: &str| ureq::get(&format!("{}{path}", fixture.base)).set("X-Voiceless-Token", TOKEN);
    let audio_status = |id: &str| {
        status(
            request(&format!("/api/audio/{id}"))
                .set("Range", "bytes=0-43")
                .call(),
        )
    };
    let id = &fixture.record_id;
    assert_eq!(status(request("/api/records").call()), 500);
    assert_eq!(audio_status(id), 206);
    let peaks = get(&fixture, &format!("/api/records/{id}/waveform?buckets=1"));
    assert_eq!(
        serde_json::from_value::<[(f32, f32); 1]>(peaks).unwrap(),
        [(0.0, 511.0 / 32768.0)]
    );
    assert_eq!(audio_status("unknown"), 404);
    assert_eq!(audio_status("00000000-0000-0000-0000-000000000000"), 404);
    db.execute("UPDATE recognition_history SET audio_path = NULL", [])
        .unwrap();
    assert_eq!(audio_status(id), 404);
    assert_eq!(
        status(request(&format!("/api/records/{id}/waveform")).call()),
        404
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn waveform_preview_covers_padded_metadata_tail_and_expiry() {
    let fixture = start().await;
    let path = fixture._root.path().join("sample.wav");
    let route = format!("/api/records/{}/waveform", fixture.record_id);
    let url = format!("{}{route}", fixture.base);
    let request = |query: &str| ureq::get(&format!("{url}{query}")).set("X-Voiceless-Token", TOKEN);
    assert_eq!(status(ureq::get(&url).call()), 403);
    let mut wav = b"RIFF\0\0\0\0WAVEJUNK\x01\0\0\0x\0".to_vec();
    wav.extend_from_slice(&wav_header(400, 16_000)[12..]);
    for _ in 0..100 {
        wav.extend_from_slice(&i16::MIN.to_le_bytes());
        wav.extend_from_slice(&16384_i16.to_le_bytes());
    }
    let riff_size = (wav.len() as u32 - 8).to_le_bytes();
    wav[4..8].copy_from_slice(&riff_size);
    std::fs::write(&path, wav).unwrap();
    assert_eq!(
        get(&fixture, &format!("{route}?buckets=100")),
        json!(vec![(-1.0, 0.5); 100])
    );
    let mut samples = wav_header(40_002, 16_000).to_vec();
    samples.resize(44 + 40_000, 0);
    samples.extend_from_slice(&i16::MIN.to_le_bytes());
    std::fs::write(&path, samples).unwrap();
    assert_eq!(
        get(&fixture, &format!("{route}?buckets=2")),
        json!([[0.0, 0.0], [-1.0, 0.0]])
    );
    let response = request("").call().unwrap();
    assert_eq!(response.header("Cache-Control"), Some("private, no-store"));
    assert_eq!(
        serde_json::from_str::<Vec<(f32, f32)>>(&response.into_string().unwrap())
            .unwrap()
            .len(),
        900
    );
    for query in ["?buckets=0", "?buckets=901"] {
        assert_eq!(status(request(query).call()), 400);
    }
    std::fs::write(&path, b"damaged WAV").unwrap();
    assert_eq!(status(request("").call()), 422);
    std::fs::remove_file(path).unwrap();
    assert_eq!(status(request("").call()), 410);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn history_zip_delivers_complete_audio_and_rejects_excess_before_download() {
    use std::io::Read;
    use voiceless::history::retention::MAX_EXPORT_BYTES;

    let fixture = start().await;
    let path = fixture._root.path().join("sample.wav");
    let audio = wav_bytes().repeat(1025);
    std::fs::write(&path, &audio).unwrap();
    let body = json!({"format":"txt", "include_audio":true}).to_string();
    let export = || {
        ureq::post(&format!("{}/api/history/export", fixture.base))
            .set("X-Voiceless-Token", TOKEN)
            .set("Content-Type", "application/json")
    };
    let archive = || {
        let response = export().send_string(&body).unwrap();
        assert_eq!(response.header("Content-Type"), Some("application/zip"));
        let len = response
            .header("Content-Length")
            .unwrap()
            .parse::<usize>()
            .unwrap();
        let mut bytes = Vec::new();
        response.into_reader().read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes.len(), len);
        bytes
    };
    let bytes = archive();
    let directory = bytes.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
    assert_eq!(&bytes[directory - audio.len()..directory], audio);
    std::fs::File::create(&path)
        .unwrap()
        .set_len(MAX_EXPORT_BYTES)
        .unwrap();
    assert_eq!(status(export().send_string(&body)), 413);
    std::fs::remove_file(path).unwrap();
    let expired = archive();
    assert!(!expired.windows(6).any(|w| w == b"audio/"));
    let text = "我去找张三峰".as_bytes();
    assert!(expired.windows(text.len()).any(|w| w == text));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn corrections_preserve_context_at_the_unicode_input_limit() {
    let fixture = start().await;
    let prefix = "界".repeat(1997);
    let result = send(
        &fixture,
        "POST",
        "/api/corrections",
        json!({
            "original": format!("{prefix}张三峰旧"), "corrected": format!("{prefix}张三丰新")
        }),
    )
    .unwrap();
    assert_eq!(
        result["suggestions"],
        json!([{"from":"张三峰", "to":"张三丰"}])
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recording_ranges_preserve_bytes_across_chunks_and_handle_expiry() {
    use std::io::Read;

    let fixture = start().await;
    let path = fixture._root.path().join("sample.wav");
    let bytes = wav_bytes().repeat(140);
    std::fs::write(&path, &bytes).unwrap();
    let url = format!(
        "{}/api/audio/{}.wav?token={TOKEN}",
        fixture.base, fixture.record_id
    );
    let request = |range: &str| ureq::get(&url).set("Range", range);
    for (range, code, expected) in [
        ("bytes=1-3,8-10", 200, &bytes[..]),
        ("bytes=-4", 200, &bytes[..]),
        ("bytes=65535-131073", 206, &bytes[65535..=131073]),
        ("bytes=131072-", 206, &bytes[131072..]),
        ("bytes=131072-999999", 206, &bytes[131072..]),
    ] {
        let reply = request(range).call().unwrap();
        assert_eq!(reply.status(), code, "{range}");
        assert_eq!(reply.header("Cache-Control"), Some("private, no-store"));
        assert_eq!(
            reply
                .header("Content-Length")
                .unwrap()
                .parse::<usize>()
                .unwrap(),
            expected.len()
        );
        let mut data = Vec::new();
        reply.into_reader().read_to_end(&mut data).unwrap();
        assert_eq!(data.as_slice(), expected, "{range}");
    }
    std::fs::write(&path, []).unwrap();
    assert_eq!(status(request("bytes=0-").call()), 416);
    assert_eq!(ureq::get(&url).call().unwrap().status(), 200);
    std::fs::remove_file(path).unwrap();
    assert_eq!(status(request("bytes=0-").call()), 410);
}

/// Reading masks the secret and reports `has_api_key`; writing `""` keeps
/// it while other keys update, both comments survive and replacements are
/// written as `[[text.replacements]]`; a hotword change sets
/// `restart_engine`; an invalid value is 400 and leaves the file
/// byte-identical; `null` clears the secret.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn config_edits_keep_comments_and_secrets_are_write_only() {
    let fixture = start().await;
    let config = get(&fixture, "/api/config");
    assert_eq!(config["cloud"]["api_key"], "");
    assert_eq!(config["cloud"]["has_api_key"], true);

    // "" keeps the secret; other keys update; comments survive.
    let saved = send(
        &fixture,
        "PUT",
        "/api/config",
        json!({"cloud": {"api_key": "", "has_api_key": true}, "text": {"hotwords": ["张三丰", "通义千问"], "replacements": [{"from": "a", "to": "b"}]}}),
    )
    .unwrap();
    assert_eq!(saved["restart_engine"], true, "hotwords bias the engine");
    let text = std::fs::read_to_string(&fixture.config_path).unwrap();
    assert!(
        text.contains("# my settings") && text.contains("# keep me"),
        "{text}"
    );
    assert!(text.contains("sk-secret"));
    assert!(text.contains("[[text.replacements]]"), "{text}");

    // An invalid value is rejected before anything is written.
    let (code, error) = send(
        &fixture,
        "PUT",
        "/api/config",
        json!({"local": {"provider": "rocm"}}),
    )
    .unwrap_err();
    assert_eq!(code, 400);
    assert!(error["error"].as_str().unwrap().contains("provider"));
    assert_eq!(std::fs::read_to_string(&fixture.config_path).unwrap(), text);

    // null clears a secret.
    send(
        &fixture,
        "PUT",
        "/api/config",
        json!({"cloud": {"api_key": null}}),
    )
    .unwrap();
    assert_eq!(get(&fixture, "/api/config")["cloud"]["has_api_key"], false);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn revision_updates_merge_fields_and_reject_overwriting_manual_edits() {
    let fixture = start().await;
    let base = get(&fixture, "/api/config");
    for fields in [
        json!({"local.provider": "vulkan"}),
        json!({"local.num_threads": 8}),
    ] {
        send(
            &fixture,
            "PUT",
            "/api/config",
            json!({"revision": base["revision"], "fields": fields}),
        )
        .unwrap();
    }
    let merged = get(&fixture, "/api/config");
    assert_eq!(merged["local"]["provider"], "vulkan");
    assert_eq!(merged["local"]["num_threads"], 8);
    let text = std::fs::read_to_string(&fixture.config_path).unwrap();
    let manually_edited = text.replace("num_threads = 8", "num_threads = 10 # manual edit");
    assert_ne!(manually_edited, text);
    std::fs::write(&fixture.config_path, &manually_edited).unwrap();
    let (code, conflict) = send(
        &fixture,
        "PUT",
        "/api/config",
        json!({"revision": merged["revision"], "fields": {"local.num_threads": 6}}),
    )
    .unwrap_err();
    assert_eq!(code, 409);
    assert_eq!(conflict["conflicts"], json!(["local.num_threads"]));
    assert_eq!(conflict["config"]["local"]["num_threads"], 10);
    assert_eq!(
        std::fs::read_to_string(&fixture.config_path).unwrap(),
        manually_edited
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stats_endpoint_reports_daily_totals_streaks_breakdowns_and_manual_typing() {
    use time::{format_description::well_known::Rfc3339, OffsetDateTime, UtcOffset};

    let fixture = start().await;
    let root = fixture._root.path();
    let record = HistoryStore::open(root.join("history.sqlite3"))
        .unwrap()
        .get(&fixture.record_id)
        .unwrap()
        .unwrap();
    let date = OffsetDateTime::parse(&record.created_at, &Rfc3339)
        .unwrap()
        .to_offset(UtcOffset::from_hms(8, 0, 0).unwrap())
        .date()
        .to_string();
    let host_date: String = rusqlite::Connection::open_in_memory()
        .unwrap()
        .query_row(
            "SELECT date(?1, 'localtime')",
            [&record.created_at],
            |row| row.get(0),
        )
        .unwrap();
    std::fs::write(
        root.join("typing_stats.json"),
        json!({
            "days": { (host_date.clone()): { "ime_chars": 800, "direct_chars": 200, "commits": 142, "paste_chars": 500 } }
        })
        .to_string(),
    )
    .unwrap();

    let stats = get(&fixture, "/api/stats?days=30&tz=480");
    assert_eq!(
        stats,
        json!({
            "days": 30, "tz_offset_minutes": 480,
            "totals": { "records": 1, "characters": 6, "duration_seconds": 0.016 },
            "today": date,
            "window_totals": { "records": 1, "characters": 6, "duration_seconds": 0.016 },
            "weeks": {
                "current": { "records": 1, "characters": 6, "duration_seconds": 0.016 },
                "previous": { "records": 0, "characters": 0, "duration_seconds": 0.0 }
            },
            "daily": [{ "date": date, "records": 1, "characters": 6, "duration_seconds": 0.016 }],
            "streak_current": 1, "streak_longest": 1, "active_days": 1,
            "providers": { "local-offline": 1 }, "modes": { "quick": 1 },
            "manual_typing_calendar": { "today": host_date, "voice_characters_today": 6 },
            "manual_typing": { (host_date): { "ime_chars": 800, "direct_chars": 200, "commits": 142, "manual_chars": 1000, "paste_chars": 500 } }
        })
    );

    // An opposing request offset can move recognition to a different date,
    // but the bridge's date keys and the host-local comparison must stay put.
    let west = get(&fixture, "/api/stats?days=1&tz=-840");
    let east = get(&fixture, "/api/stats?days=1&tz=840");
    assert_ne!(west["daily"][0]["date"], east["daily"][0]["date"]);
    for shifted in [west, east] {
        assert_eq!(
            shifted["manual_typing_calendar"],
            stats["manual_typing_calendar"]
        );
        assert_eq!(shifted["manual_typing"], stats["manual_typing"]);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stats_endpoint_requires_loopback_and_token_and_handles_empty_history() {
    let fixture = start().await;
    let url = format!("{}/api/stats", fixture.base);
    assert_eq!(status(ureq::get(&url).call()), 403);
    assert_eq!(
        status(
            ureq::get(&url)
                .set("Host", "example.com")
                .set("X-Voiceless-Token", TOKEN)
                .call()
        ),
        421
    );

    send(
        &fixture,
        "DELETE",
        &format!("/api/records/{}", fixture.record_id),
        json!({}),
    )
    .unwrap();
    assert_eq!(
        get(&fixture, "/api/stats"),
        json!({
            "days": 182, "tz_offset_minutes": 0,
            "totals": { "records": 0, "characters": 0, "duration_seconds": 0.0 },
            "today": time::OffsetDateTime::now_utc().date().to_string(),
            "window_totals": { "records": 0, "characters": 0, "duration_seconds": 0.0 },
            "weeks": {
                "current": { "records": 0, "characters": 0, "duration_seconds": 0.0 },
                "previous": { "records": 0, "characters": 0, "duration_seconds": 0.0 }
            },
            "manual_typing_calendar": {
                "today": rusqlite::Connection::open_in_memory().unwrap()
                    .query_row("SELECT date('now', 'localtime')", [], |row| row.get::<_, String>(0)).unwrap(),
                "voice_characters_today": 0
            },
            "daily": [], "streak_current": 0, "streak_longest": 0, "active_days": 0,
            "providers": {}, "modes": {}, "manual_typing": {}
        })
    );
    let capped = get(&fixture, "/api/stats?days=500&tz=-999");
    assert_eq!(capped["days"], 366);
    assert_eq!(capped["tz_offset_minutes"], -840);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn config_export_and_clear_omit_credentials_and_keep_other_keys() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = start().await;
    let saved = send(
        &fixture,
        "PUT",
        "/api/config",
        json!({"doubao": {
            "api_key": "test-doubao-secret", "access_key": "test-access-secret"
        }}),
    )
    .unwrap();
    assert_eq!(saved["ok"], true);
    let masked = get(&fixture, "/api/config");
    let cleared = send(
        &fixture,
        "PUT",
        "/api/config",
        json!({
            "revision": masked["revision"], "fields": {"doubao.api_key": null}
        }),
    )
    .unwrap();
    assert_eq!(cleared["config"]["doubao"]["has_api_key"], false);
    assert_eq!(cleared["config"]["doubao"]["has_access_key"], true);
    assert_eq!(cleared["config"]["cloud"]["has_api_key"], true);
    let exported = get(&fixture, "/api/config/template");
    let text = exported["toml"].as_str().unwrap();
    assert!(!text.contains("sk-secret") && !text.contains("test-access-secret"));
    let template = voiceless::config::AppConfig::from_toml(text).unwrap();
    assert!(template.cloud.api_key.is_empty());
    assert!(template.doubao.access_key.is_empty());
    assert_eq!(template.text.hotwords, ["张三丰"]);
    assert_eq!(
        std::fs::metadata(&fixture.config_path)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn changing_the_active_paraformer_path_requires_engine_reload() {
    let fixture = start().await;
    send(
        &fixture,
        "PUT",
        "/api/config",
        json!({"asr": {"streaming_backend": "local-streaming"}}),
    )
    .unwrap();
    let response = send(
        &fixture,
        "PUT",
        "/api/config",
        json!({"asr": {"local_model_dir": "/models/other-paraformer"}}),
    )
    .unwrap();
    assert_eq!(response["restart_engine"], true);
}

/// A `config` in the body (hotword 张三丰 plus the default filler removal)
/// is applied instead of the saved rules; a regex rule that does not
/// compile is 400.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn text_preview_uses_the_unsaved_rules() {
    let fixture = start().await;
    let preview = send(
        &fixture,
        "POST",
        "/api/text/preview",
        json!({"text": "呃，我去找张三峰", "config": {"hotwords": ["张三丰"]}}),
    )
    .unwrap();
    assert_eq!(preview["text"], "我去找张三丰");
    let (code, _) = send(
        &fixture,
        "POST",
        "/api/text/preview",
        json!({"text": "x", "config": {"rules": [{"pattern": "(", "replace": ""}]}}),
    )
    .unwrap_err();
    assert_eq!(code, 400);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn vocabulary_preserves_import_conflicts_and_scoped_rule_order() {
    let f = start().await;
    let merged = send(
        &f,
        "POST",
        "/api/text/vocabulary/merge",
        json!({
            "base": {"replacements": [{"from":"x","to":"first"},{"from":"x","to":"second"}]},
            "incoming": {
                "hotwords": [" alpha ", "alpha"],
                "replacements": [{"from":"x","to":"first"},{"from":"x","to":"second"},
                    {"from":"z","to":"ok"},{"from":"z","to":"conflict"}],
                "rules": [{"pattern":"^q","replace":"new"},{"pattern":"^q","replace":"other"}]
            }
        }),
    )
    .unwrap();
    assert_eq!(
        merged["terms"],
        json!({"hotwords":["alpha"],
        "replacements":[{"from":"x","to":"first"},{"from":"x","to":"second"},{"from":"z","to":"ok"}],
        "rules":[{"pattern":"^q","replace":"new"}]})
    );
    assert_eq!(
        merged["report"],
        json!({"added":3,"duplicates":2,"conflicts":[
        {"kind":"replacement","key":"x"},{"kind":"replacement","key":"z"},{"kind":"regex","key":"^q"}]})
    );
    let config = json!({
        "replacements":[{"from":"a","to":"global"},{"from":"both","to":"done"}],
        "scopes":[
            {"mode":"quick","project":"docs","terms":{"replacements":[{"from":"a","to":"both"}]}},
            {"project":"docs","terms":{"replacements":[{"from":"a","to":"project"}]}},
            {"mode":"quick","terms":{"replacements":[{"from":"a","to":"mode"}]}}
        ]
    });
    for (mode, project, expected) in [
        ("quick", "docs", "done"),
        ("quick", "other", "mode"),
        ("other", "docs", "project"),
        ("other", "other", "global"),
    ] {
        let result = send(
            &f,
            "POST",
            "/api/text/preview",
            json!({"text":"a","mode":mode,"project":project,"config":config}),
        )
        .unwrap();
        assert_eq!(result["text"], expected);
    }
}

/// Custom mode create/update/delete round-trips and deleting a built-in is
/// 409; the organize prompt saves through the comment-preserving writer;
/// the correction diff suggests exactly `张三峰 → 张三丰`; `/api/status`
/// and `/api/logs` are 503 without a daemon.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn modes_prompt_corrections_and_live_endpoints() {
    let fixture = start().await;
    let created = send(
        &fixture,
        "POST",
        "/api/modes",
        json!({"name": "邮件", "prompt": "写成邮件：{text}", "processing_label": "写邮件中"}),
    )
    .unwrap();
    let id = created["id"].as_str().unwrap().to_owned();
    let updated = send(
        &fixture,
        "PUT",
        &format!("/api/modes/{id}"),
        json!({"name": "正式邮件"}),
    )
    .unwrap();
    assert_eq!(updated["name"], "正式邮件");
    let builtin = get(&fixture, "/api/modes")[0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (code, _) = send(
        &fixture,
        "DELETE",
        &format!("/api/modes/{builtin}"),
        json!(null),
    )
    .unwrap_err();
    assert_eq!(code, 409);
    send(&fixture, "DELETE", &format!("/api/modes/{id}"), json!(null)).unwrap();

    send(
        &fixture,
        "POST",
        "/api/prompt",
        json!({"prompt": "整理：{text}"}),
    )
    .unwrap();
    assert_eq!(get(&fixture, "/api/prompt")["prompt"], "整理：{text}");
    assert!(std::fs::read_to_string(&fixture.config_path)
        .unwrap()
        .contains("# keep me"));

    let suggestions = send(
        &fixture,
        "POST",
        "/api/corrections",
        json!({"original": "我去找张三峰聊聊", "corrected": "我去找张三丰聊聊"}),
    )
    .unwrap();
    assert_eq!(
        suggestions["suggestions"],
        json!([{"from": "张三峰", "to": "张三丰"}])
    );

    for path in ["/api/status", "/api/logs"] {
        let response = ureq::get(&format!("{}{path}", fixture.base))
            .set("X-Voiceless-Token", TOKEN)
            .call();
        assert_eq!(status(response), 503, "{path} without a daemon");
    }
}
