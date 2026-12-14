//! Each test has a private revision history so concurrent tests cannot evict it.

use super::*;
use serde_json::json;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

/// A comment to keep, a secret to keep out of every answer, and a `[local]`
/// section with two fields to edit.
const SEED: &str = concat!(
    "# my settings\n[cloud]\napi_key = \"sk-stored\" # keep me\n\n",
    "[local]\nprovider = \"cpu\" # device\nnum_threads = 4\n",
);

struct Fixture {
    config: PathBuf,
    _root: tempfile::TempDir,
}

/// A `config.toml` holding `text`, 0600, in a temp dir of its own.
fn fixture(text: &str) -> Fixture {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("config.toml");
    write(&config, text);
    Fixture {
        config,
        _root: root,
    }
}

/// Replace the file the way a file editor does: no lock, no validation.
fn write(config: &Path, text: &str) {
    fs::write(config, text).unwrap();
    #[cfg(unix)]
    fs::set_permissions(config, PermissionsExt::from_mode(0o600)).unwrap();
}

/// The permission bits of `path`.
#[cfg(unix)]
fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn read(config: &Path, store: &Store) -> ConfigRead {
    store.read(config, |_| false).unwrap()
}

fn save(fixture: &Fixture, store: &Store, body: &Value) -> Result<Saved, UpdateError> {
    store.save(&fixture.config, body)
}

fn checked(revision: &str, path: &str, value: Value) -> Value {
    json!({"revision": revision, "fields": { (path): value }})
}

/// The conflict an update was refused with.
fn refused(result: Result<Saved, UpdateError>) -> Conflict {
    match result {
        Err(UpdateError::Conflict(conflict)) => conflict,
        Err(error) => panic!("expected a conflict, got {error:?}"),
        Ok(_) => panic!("expected a conflict, but the update was written"),
    }
}

/// The config loader's message for an update it rejected.
fn rejected(result: Result<Saved, UpdateError>) -> String {
    match result {
        Err(UpdateError::Invalid(message)) => message,
        Err(error) => panic!("expected an invalid update, got {error:?}"),
        Ok(_) => panic!("expected an invalid update, but it was written"),
    }
}

/// `Mac` under the zero-padded `key` gives `expected` for `message`.
fn assert_mac(key: &[u8], message: &[u8], expected: &str) {
    let mut padded = [0_u8; 32];
    padded[..key.len()].copy_from_slice(key);
    let tag = Mac::new(padded).tag(message);
    let hex: String = tag.iter().map(|byte| format!("{byte:02x}")).collect();
    assert_eq!(hex, expected);
}

#[test]
fn mac_is_hmac_sha256() {
    // RFC 4231, test cases 1 to 4. Their keys are shorter than the process
    // key, and HMAC zero-pads a key to the block size either way.
    assert_mac(
        &[0x0b; 20],
        b"Hi There",
        "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7",
    );
    assert_mac(
        b"Jefe",
        b"what do ya want for nothing?",
        "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843",
    );
    assert_mac(
        &[0xaa; 20],
        &[0xdd; 50],
        "773ea91e36800e46854db8ebd09181a72959098b3ef8c122d9635514ced565fe",
    );
    let ascending: Vec<u8> = (0x01..=0x19).collect();
    assert_mac(
        &ascending,
        &[0xcd; 50],
        "82558a389a443c0ea4cc819899f2083a85f0faa3e578f8077a2e3ff46729665b",
    );

    // A key as long as the process key.
    let message = concat!(
        "This is a test using a larger than block-size key and a larger than ",
        "block-size data. The key needs to be hashed before being used by the ",
        "HMAC algorithm."
    );
    assert_mac(
        &[0xaa; 32],
        message.as_bytes(),
        "de22d3217492ee0e9ce716e75fbbf8060d46530ab10e6c81dc8823c23c52b1e0",
    );
}

#[test]
fn edits_of_different_fields_from_one_revision_are_both_kept() {
    let fixture = fixture(SEED);
    let store = Store::default();
    let revision = read(&fixture.config, &store).revision;
    let device = checked(&revision, "local.provider", json!("vulkan"));
    let threads = checked(&revision, "local.num_threads", json!(8));

    let device = save(&fixture, &store, &device).unwrap();
    let threads = save(&fixture, &store, &threads).unwrap();

    assert!(
        device.restart_engine && threads.restart_engine,
        "[local] builds the engine"
    );
    assert_ne!(threads.file.unwrap().revision, revision);
    let config = AppConfig::load(&fixture.config).unwrap();
    assert_eq!(config.local.provider.as_deref(), Some("vulkan"));
    assert_eq!(config.local.num_threads, 8);
    let text = fs::read_to_string(&fixture.config).unwrap();
    for comment in ["# my settings", "# keep me", "# device"] {
        assert!(text.contains(comment), "{text}");
    }
}

#[test]
fn a_field_changed_by_another_writer_is_not_overwritten() {
    let fixture = fixture(SEED);
    let store = Store::default();
    let revision = read(&fixture.config, &store).revision;
    let device = checked(&revision, "local.provider", json!("vulkan"));
    let written = save(&fixture, &store, &device).unwrap();

    let again = checked(&revision, "local.provider", json!("cuda"));
    let conflict = refused(save(&fixture, &store, &again));

    assert_eq!(conflict.fields, ["local.provider"]);
    assert_eq!(conflict.current.revision, written.file.unwrap().revision);
    assert_eq!(conflict.current.config["local"]["provider"], "vulkan");
}

#[test]
fn a_field_changed_by_a_file_editor_is_not_overwritten() {
    let fixture = fixture(SEED);
    let store = Store::default();
    let revision = read(&fixture.config, &store).revision;
    write(&fixture.config, &SEED.replace("\"cpu\"", "\"cuda\""));

    let device = checked(&revision, "local.provider", json!("vulkan"));
    let conflict = refused(save(&fixture, &store, &device));
    assert_eq!(conflict.fields, ["local.provider"]);

    // Another field of the same stale revision still merges onto the edited
    // file.
    let threads = checked(&revision, "local.num_threads", json!(8));
    save(&fixture, &store, &threads).unwrap();
    let config = AppConfig::load(&fixture.config).unwrap();
    assert_eq!(config.local.provider.as_deref(), Some("cuda"));
    assert_eq!(config.local.num_threads, 8);
}

#[test]
fn an_unrelated_file_edit_is_merged_and_kept() {
    let fixture = fixture(SEED);
    let store = Store::default();
    let revision = read(&fixture.config, &store).revision;
    let edited = format!("{SEED}\n# added by hand\n[audio]\ncues = true\n");
    write(&fixture.config, &edited);
    let audio = checked(&revision, "history.save_audio", json!(false));

    let saved = save(&fixture, &store, &audio).unwrap();

    assert!(
        !saved.restart_engine,
        "history is not read when the engine is built"
    );
    let text = fs::read_to_string(&fixture.config).unwrap();
    assert!(
        text.contains("# added by hand") && text.contains("cues = true"),
        "{text}"
    );
    let config = AppConfig::load(&fixture.config).unwrap();
    assert!(!config.history.save_audio && config.audio.cues);
}

#[test]
fn clearing_and_replacing_a_secret_from_one_revision_conflict() {
    let fixture = fixture(SEED);
    let store = Store::default();
    let revision = read(&fixture.config, &store).revision;
    let clear = checked(&revision, "cloud.api_key", Value::Null);
    save(&fixture, &store, &clear).unwrap();
    let text = fs::read_to_string(&fixture.config).unwrap();
    assert!(!text.contains("sk-stored"), "{text}");

    let replace = checked(&revision, "cloud.api_key", json!("sk-new"));
    let conflict = refused(save(&fixture, &store, &replace));

    assert_eq!(conflict.fields, ["cloud.api_key"]);
    assert_eq!(conflict.current.config["cloud"]["api_key"], "");
}

#[test]
fn an_unknown_revision_conflicts_in_every_field_and_writes_nothing() {
    let fixture = fixture(SEED);
    let store = Store::default();
    let conflict = refused(store.apply(
        &fixture.config,
        Edit {
            revision: Some("never-handed-out"),
            fields: vec![
                Field {
                    section: "local",
                    key: "provider",
                    value: &json!("vulkan"),
                },
                Field {
                    section: "local",
                    key: "num_threads",
                    value: &json!(8),
                },
            ],
        },
    ));

    assert_eq!(conflict.fields, ["local.provider", "local.num_threads"]);
    assert_eq!(fs::read_to_string(&fixture.config).unwrap(), SEED);
}

#[test]
fn a_revision_the_runtime_forgot_conflicts_in_every_field() {
    let fixture = fixture(SEED);
    let store = Store::default();
    let revision = read(&fixture.config, &store).revision;
    let threads = checked(&revision, "local.num_threads", json!(8));
    save(&fixture, &store, &threads).unwrap();
    for index in 0..REVISIONS_REMEMBERED {
        store
            .snapshot(format!("older-{index}"), &AppConfig::default())
            .unwrap();
    }

    let device = checked(&revision, "local.provider", json!("vulkan"));
    let conflict = refused(save(&fixture, &store, &device));

    assert_eq!(conflict.fields, ["local.provider"]);
}

#[test]
fn an_empty_secret_keeps_the_stored_one_and_writes_nothing() {
    let fixture = fixture(SEED);
    let store = Store::default();
    let revision = read(&fixture.config, &store).revision;
    let keep = checked(&revision, "cloud.api_key", json!(""));

    let saved = save(&fixture, &store, &keep).unwrap();

    assert_eq!(saved.file.unwrap().revision, revision);
    assert!(!saved.restart_engine);
    assert_eq!(fs::read_to_string(&fixture.config).unwrap(), SEED);
}

#[test]
fn an_invalid_value_is_refused_before_anything_is_written() {
    let fixture = fixture(SEED);
    let store = Store::default();
    let revision = read(&fixture.config, &store).revision;
    let device = checked(&revision, "local.provider", json!("rocm"));

    let message = rejected(save(&fixture, &store, &device));

    assert!(message.contains("provider"), "{message}");
    assert_eq!(fs::read_to_string(&fixture.config).unwrap(), SEED);
}

#[test]
fn only_section_key_paths_are_fields() {
    for path in ["local", "local.provider.extra", ".provider", "local.", ""] {
        let mut body = json!({ "revision": "r", "fields": {} });
        body["fields"][path] = json!(1);
        let message = match requested_edit(&body) {
            Err(message) => message,
            Ok(_) => panic!("{path:?} must not be a field"),
        };
        assert!(
            message.contains("is not a `section.key` path"),
            "{path}: {message}"
        );
    }

    // `has_*` flags belong to the answer; they are not fields of the config.
    let fixture = fixture(SEED);
    let store = Store::default();
    let revision = read(&fixture.config, &store).revision;
    let body = json!({ "revision": revision, "fields": { "cloud.has_api_key": true } });
    let message = rejected(save(&fixture, &store, &body));
    assert!(
        message.contains("unknown field") && message.contains("has_api_key"),
        "{message}"
    );
}

#[test]
fn a_missing_file_is_created_with_only_the_edited_fields() {
    let fixture = fixture("");
    fs::remove_file(&fixture.config).unwrap();
    let store = Store::default();
    let revision = read(&fixture.config, &store).revision;
    let cues = checked(&revision, "audio.cues", json!(true));

    save(&fixture, &store, &cues).unwrap();

    let text = fs::read_to_string(&fixture.config).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines, ["[audio]", "cues = true"]);
    let config = AppConfig::load(&fixture.config).unwrap();
    assert_eq!(config.local.provider, None, "absent stays absent");
    #[cfg(unix)]
    assert_eq!(mode(&fixture.config), 0o600);
}

#[cfg(unix)]
#[test]
fn the_config_and_its_lock_file_stay_private() {
    let fixture = fixture("# no secrets yet\n[local]\nnum_threads = 4\n");
    let lock = fixture.config.with_extension("toml.lock");
    assert!(!lock.exists());
    fs::set_permissions(&fixture.config, PermissionsExt::from_mode(0o644)).unwrap();
    let store = Store::default();
    let revision = read(&fixture.config, &store).revision;
    let threads = checked(&revision, "local.num_threads", json!(2));

    save(&fixture, &store, &threads).unwrap();

    assert_eq!((mode(&fixture.config), mode(&lock)), (0o600, 0o600));
}

#[test]
fn a_second_writer_waits_for_the_lock_and_gives_up_after_its_wait() {
    let fixture = fixture(SEED);
    let held = lock_writers(&fixture.config, WRITER_WAIT).unwrap();

    let error = lock_writers(&fixture.config, Duration::from_millis(20)).unwrap_err();

    assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
    drop(held);
    lock_writers(&fixture.config, Duration::from_millis(20)).unwrap();
}

#[test]
fn concurrent_writers_each_keep_their_own_field() {
    let fixture = fixture(SEED);
    let store = Store::default();
    let revision = read(&fixture.config, &store).revision;
    let edits = [
        ("asr.batch_backend", json!("local")),
        ("asr.fallback_backend", json!("local-offline")),
        ("audio.pause_media", json!(false)),
        ("audio.cues", json!(true)),
        ("cloud.timeout_seconds", json!(12.5)),
        ("console.port", json!(8791)),
        ("doubao.enable_ddc", json!(true)),
        ("history.save_audio", json!(false)),
        ("hotkey.mode", json!("quick")),
        ("inject.preedit", json!(false)),
        ("local.fast_preview", json!(true)),
        ("local.num_threads", json!(3)),
        ("processing.model", json!("other-model")),
        ("text.strip_trailing_period", json!(true)),
    ];
    std::thread::scope(|scope| {
        for (path, value) in &edits {
            let (config, revision) = (fixture.config.as_path(), revision.as_str());
            let store = &store;
            scope.spawn(move || {
                let edit = checked(revision, path, value.clone());
                store.save(config, &edit).unwrap();
            });
        }
    });

    let loaded = AppConfig::load(&fixture.config).unwrap();
    let config: Value = serde_json::to_value(loaded).unwrap();
    for (path, value) in edits {
        let (section, key) = path.split_once('.').unwrap();
        assert_eq!(config[section][key], value, "{path}");
    }
    let text = fs::read_to_string(&fixture.config).unwrap();
    assert!(text.contains("# keep me"), "{text}");
}
