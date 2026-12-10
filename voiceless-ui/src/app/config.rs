//! Editable settings based on the console's masked effective configuration.

use crate::api::client::ApiError;
use serde_json::{Map, Value};

// These match the console's credential fields in rust/src/config.rs.
const SECRET_MARKERS: [(&str, &str); 4] = [
    ("cloud.api_key", "cloud.has_api_key"),
    ("doubao.api_key", "doubao.has_api_key"),
    ("doubao.access_key", "doubao.has_access_key"),
    ("processing.api_key", "processing.has_api_key"),
];

type Fields = Map<String, Value>;

fn value_at<'a>(config: &'a Fields, path: &str) -> Option<&'a Value> {
    let (section, key) = path.split_once('.')?;
    config.get(section)?.get(key)
}

fn secret_marker(path: &str) -> Option<&'static str> {
    SECRET_MARKERS
        .iter()
        .find_map(|&(secret, marker)| (secret == path).then_some(marker))
}

// Null is an explicit reset even when the effective setting is absent.
// Blank credentials cancel a pending edit and keep the stored secret.
fn is_change(config: &Fields, path: &str, value: &Value) -> bool {
    if secret_marker(path).is_some() {
        return value.as_str() != Some("");
    }
    value.is_null() || value_at(config, path) != Some(value)
}

pub struct SaveRequest {
    pub id: u64,
    pub revision: String,
    pub fields: Fields,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveOutcome {
    Saved,
    Conflict,
    Rejected,
    InvalidResponse,
    Ignored,
}

struct PendingSave {
    id: u64,
    // Keep edits back to the old baseline too: a successful reply can
    // replace that baseline with the value submitted by this request.
    later_edits: Fields,
    new_paths: std::collections::BTreeSet<String>,
}

pub struct ConfigConflict {
    pub revision: String,
    pub fields: Vec<String>,
    config: Fields,
}

impl ConfigConflict {
    fn from_response(response: &mut Value) -> Option<Self> {
        let Value::String(revision) = response.get_mut("revision")?.take() else {
            return None;
        };
        let Value::Object(config) = response.get_mut("config")?.take() else {
            return None;
        };
        let Value::Array(fields) = response.get_mut("conflicts")?.take() else {
            return None;
        };
        if fields.is_empty() {
            return None;
        }
        let fields = fields
            .into_iter()
            .map(|field| match field {
                Value::String(path) => Some(path),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Self {
            revision,
            fields,
            config,
        })
    }

    pub fn value(&self, path: &str) -> Option<&Value> {
        if secret_marker(path).is_some() {
            return None;
        }
        value_at(&self.config, path)
    }

    pub fn secret_is_set(&self, path: &str) -> Option<bool> {
        value_at(&self.config, secret_marker(path)?)?.as_bool()
    }
}

#[derive(Clone, Copy)]
pub enum ConflictResolution {
    UseCurrent,
    Overwrite,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplyState<'a> {
    Unknown,
    Pending,
    Queued,
    Loading,
    Applied,
    Failed(Option<&'a str>),
}

struct ApplyStatus {
    active_revision: String,
    target_revision: Option<String>,
    phase: String,
    error: Option<String>,
}

pub struct ConfigDraft {
    revision: String,
    config: Fields,
    fields: Fields,
    last_save_id: u64,
    pending_save: Option<PendingSave>,
    conflict: Option<ConfigConflict>,
    save_error: Option<String>,
    restart_engine: bool,
    apply: Option<ApplyStatus>,
}

impl ConfigDraft {
    pub fn from_config(response: Value) -> Option<Self> {
        let Value::Object(mut config) = response else {
            return None;
        };
        let Value::String(revision) = config.remove("revision")? else {
            return None;
        };
        Some(Self {
            revision,
            config,
            fields: Fields::new(),
            last_save_id: 0,
            pending_save: None,
            conflict: None,
            save_error: None,
            restart_engine: false,
            apply: None,
        })
    }

    pub fn revision(&self) -> &str {
        &self.revision
    }

    pub fn value(&self, path: &str) -> Option<&Value> {
        if secret_marker(path).is_some() {
            return None;
        }
        self.fields
            .get(path)
            .or_else(|| value_at(self.current_config(), path))
    }

    pub fn secret_is_set(&self, path: &str) -> Option<bool> {
        let marker = secret_marker(path)?;
        if let Some(edit) = self.fields.get(path) {
            match edit {
                Value::Null => return Some(false),
                Value::String(value) => return Some(!value.is_empty()),
                _ => {}
            }
        }
        value_at(self.current_config(), marker)?.as_bool()
    }

    pub fn edit(&mut self, path: &str, value: Value) {
        if SECRET_MARKERS.iter().any(|&(_, marker)| marker == path) {
            return;
        }
        let changed = is_change(self.current_config(), path, &value);
        if !changed && !self.fields.contains_key(path) {
            return;
        }
        if let Some(pending) = &mut self.pending_save {
            if !pending.later_edits.contains_key(path) && !self.fields.contains_key(path) {
                pending.new_paths.insert(path.to_owned());
            }
            pending.later_edits.insert(path.to_owned(), value.clone());
        }
        if changed {
            self.fields.insert(path.to_owned(), value);
        } else {
            self.fields.remove(path);
        }
    }

    pub fn discard_edit(&mut self, path: &str) {
        if !self.is_saving() {
            self.fields.remove(path);
        }
    }

    pub fn is_dirty(&self) -> bool {
        !self.fields.is_empty()
    }

    pub fn is_saving(&self) -> bool {
        self.pending_save.is_some()
    }

    pub fn begin_save(&mut self) -> Option<SaveRequest> {
        if !self.is_dirty() || self.is_saving() || self.conflict.is_some() {
            return None;
        }
        self.last_save_id += 1;
        let id = self.last_save_id;
        self.pending_save = Some(PendingSave {
            id,
            later_edits: Fields::new(),
            new_paths: Default::default(),
        });
        self.save_error = None;
        Some(SaveRequest {
            id,
            revision: self.revision.clone(),
            fields: self.fields.clone(),
        })
    }

    pub fn finish_save(&mut self, id: u64, result: Result<Value, ApiError>) -> SaveOutcome {
        let Some(pending) = self.pending_save.take_if(|save| save.id == id) else {
            return SaveOutcome::Ignored;
        };
        match result {
            Ok(response) => self.accept_save(response, pending.later_edits),
            Err(mut error) => {
                if error.status == Some(409)
                    && let Some(mut conflict) = ConfigConflict::from_response(&mut error.body)
                {
                    // The server only compared the submitted fields. A newly
                    // edited secret may have changed behind the same mask.
                    for path in pending.new_paths {
                        let changed = secret_marker(&path).is_some()
                            || value_at(&self.config, &path) != value_at(&conflict.config, &path);
                        if changed && self.fields.contains_key(&path) {
                            conflict.fields.push(path);
                        }
                    }
                    self.conflict = Some(conflict);
                    return SaveOutcome::Conflict;
                }
                self.save_error = Some(error.message);
                SaveOutcome::Rejected
            }
        }
    }

    fn accept_save(&mut self, mut response: Value, mut edits: Fields) -> SaveOutcome {
        let Some(restart_engine) = response.get("restart_engine").and_then(Value::as_bool) else {
            return SaveOutcome::InvalidResponse;
        };
        let Some(Value::String(revision)) = response.get_mut("revision").map(Value::take) else {
            return SaveOutcome::InvalidResponse;
        };
        let Some(Value::Object(config)) = response.get_mut("config").map(Value::take) else {
            return SaveOutcome::InvalidResponse;
        };
        if response.get("ok").and_then(Value::as_bool) != Some(true) {
            return SaveOutcome::InvalidResponse;
        }
        edits.retain(|path, value| is_change(&config, path, value));
        self.fields = edits;
        self.revision = revision;
        self.config = config;
        self.restart_engine |= restart_engine;
        self.clear_applied_restart();
        SaveOutcome::Saved
    }

    pub fn conflict(&self) -> Option<&ConfigConflict> {
        self.conflict.as_ref()
    }

    pub fn resolve_conflict(&mut self, resolution: ConflictResolution) -> bool {
        let Some(conflict) = self.conflict.take() else {
            return false;
        };
        self.fields.retain(|path, value| {
            let keep = match resolution {
                ConflictResolution::UseCurrent => !conflict.fields.contains(path),
                ConflictResolution::Overwrite => true,
            };
            keep && is_change(&conflict.config, path, value)
        });
        self.revision = conflict.revision;
        self.config = conflict.config;
        self.clear_applied_restart();
        true
    }

    pub fn save_error(&self) -> Option<&str> {
        self.save_error.as_deref()
    }

    /// Accepts the nested `config_apply` value from the latest runtime status.
    /// Pass `null` when the runtime disconnects.
    pub fn update_apply(&mut self, report: &Value) {
        self.apply = report["active_revision"]
            .as_str()
            .map(|active| ApplyStatus {
                active_revision: active.to_owned(),
                target_revision: report["target_revision"].as_str().map(str::to_owned),
                phase: report["state"].as_str().unwrap_or_default().to_owned(),
                error: report["error"].as_str().map(str::to_owned),
            });
        self.clear_applied_restart();
    }

    pub fn active_revision(&self) -> Option<&str> {
        self.apply
            .as_ref()
            .map(|report| report.active_revision.as_str())
    }

    pub fn apply_state(&self) -> ApplyState<'_> {
        let Some(report) = &self.apply else {
            return if self.restart_engine {
                ApplyState::Pending
            } else {
                ApplyState::Unknown
            };
        };
        // Only a report targeting the saved revision describes its apply.
        if report.target_revision.as_deref() == Some(self.revision()) {
            match report.phase.as_str() {
                "queued" => return ApplyState::Queued,
                "loading" => return ApplyState::Loading,
                "failed" => return ApplyState::Failed(report.error.as_deref()),
                _ => {}
            }
        }
        if report.active_revision == self.revision {
            ApplyState::Applied
        } else {
            ApplyState::Pending
        }
    }

    /// The revision to send in `POST /api/engine/reload`.
    pub fn apply_revision(&self) -> Option<&str> {
        (self.conflict.is_none()
            && !self.is_saving()
            && matches!(
                self.apply_state(),
                ApplyState::Pending | ApplyState::Failed(_)
            ))
        .then(|| self.revision())
    }

    fn clear_applied_restart(&mut self) {
        if self.active_revision() == Some(self.revision()) {
            self.restart_engine = false;
        }
    }

    fn current_config(&self) -> &Fields {
        self.conflict
            .as_ref()
            .map_or(&self.config, |conflict| &conflict.config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn defaults() -> Value {
        // GET /api/config serializes effective settings even for an empty TOML file.
        json!({
            "revision": "r1",
            "asr": {"streaming_backend": "cloud-realtime"},
            "inject": {"prefer": "wtype"},
            "history": {"save_audio": true},
            "audio": {"pause_media": true, "cues": false},
            "local": {"num_threads": 4},
            "cloud": {"api_key": "", "has_api_key": true}
        })
    }

    fn saved(revision: &str, restart_engine: bool, mut config: Value) -> Value {
        config.as_object_mut().unwrap().remove("revision");
        json!({
            "ok": true,
            "revision": revision,
            "restart_engine": restart_engine,
            "config": config
        })
    }

    fn error(status: u16, body: Value) -> ApiError {
        ApiError {
            status: Some(status),
            message: body["error"].as_str().unwrap().to_owned(),
            body,
        }
    }

    fn apply(state: &str, active: &str, target: Option<&str>, error: Option<&str>) -> Value {
        json!({
            "state": state,
            "active_revision": active,
            "target_revision": target,
            "error": error
        })
    }

    #[test]
    fn displays_daemon_effective_defaults_and_only_sends_differences() {
        let mut draft = ConfigDraft::from_config(defaults()).unwrap();
        for (path, value) in [
            ("asr.streaming_backend", json!("cloud-realtime")),
            ("inject.prefer", json!("wtype")),
            ("history.save_audio", json!(true)),
            ("audio.pause_media", json!(true)),
            ("audio.cues", json!(false)),
        ] {
            assert_eq!(draft.value(path), Some(&value));
            draft.edit(path, value);
        }
        assert!(!draft.is_dirty());
        assert!(draft.begin_save().is_none());
        draft.edit("audio.cues", json!(true));
        draft.edit("inject.prefer", json!("copy"));
        draft.edit("inject.prefer", json!("wtype"));
        let save = draft.begin_save().unwrap();
        assert_eq!(save.revision, "r1");
        assert_eq!(Value::Object(save.fields), json!({"audio.cues": true}));
        assert!(draft.is_saving());
        assert!(draft.begin_save().is_none());
    }

    #[test]
    fn null_removes_a_setting_and_daemon_response_supplies_the_reset_value() {
        let mut loaded = defaults();
        loaded["inject"]["prefer"] = json!("copy");
        let mut draft = ConfigDraft::from_config(loaded).unwrap();
        draft.edit("inject.prefer", Value::Null);
        let request = draft.begin_save().unwrap();
        assert_eq!(
            Value::Object(request.fields),
            json!({"inject.prefer": null})
        );
        assert_eq!(
            draft.finish_save(request.id, Ok(saved("r2", false, defaults()))),
            SaveOutcome::Saved
        );
        assert_eq!(draft.revision(), "r2");
        assert_eq!(draft.value("inject.prefer"), Some(&json!("wtype")));
        assert!(!draft.is_dirty());
    }

    #[test]
    fn credentials_are_write_only_and_blank_discards_replacement() {
        let mut draft = ConfigDraft::from_config(defaults()).unwrap();
        assert_eq!(draft.secret_is_set("cloud.api_key"), Some(true));
        assert_eq!(draft.value("cloud.api_key"), None);
        draft.edit("cloud.has_api_key", json!(false));
        assert!(!draft.is_dirty());
        draft.edit("cloud.api_key", json!("replacement"));
        assert_eq!(draft.value("cloud.api_key"), None);
        draft.edit("cloud.api_key", json!(""));
        assert!(!draft.is_dirty());

        draft.edit("cloud.api_key", json!("replacement"));
        let request = draft.begin_save().unwrap();
        assert_eq!(
            Value::Object(request.fields),
            json!({"cloud.api_key": "replacement"})
        );
        draft.edit("cloud.api_key", json!(""));
        draft.finish_save(request.id, Ok(saved("r2", false, defaults())));
        assert!(!draft.is_dirty());

        draft.edit("cloud.api_key", Value::Null);
        assert_eq!(draft.secret_is_set("cloud.api_key"), Some(false));
        let request = draft.begin_save().unwrap();
        assert_eq!(
            Value::Object(request.fields),
            json!({"cloud.api_key": null})
        );
        let mut cleared = defaults();
        cleared["cloud"]["has_api_key"] = json!(false);
        draft.finish_save(request.id, Ok(saved("r3", false, cleared)));
        assert_eq!(draft.secret_is_set("cloud.api_key"), Some(false));
        assert!(!draft.is_dirty());
    }

    #[test]
    fn successful_save_uses_server_values_and_keeps_edits_made_during_request() {
        let mut draft = ConfigDraft::from_config(defaults()).unwrap();
        draft.edit("inject.prefer", json!("copy"));
        draft.edit("audio.cues", json!(true));
        let request = draft.begin_save().unwrap();
        draft.edit("inject.prefer", json!("wtype"));
        draft.edit("history.save_audio", json!(false));
        draft.edit("local.num_threads", json!(4));
        let mut committed = defaults();
        committed["inject"]["prefer"] = json!("copy");
        committed["audio"]["cues"] = json!(true);
        committed["local"]["num_threads"] = json!(8);
        assert_eq!(
            draft.finish_save(request.id, Ok(saved("r2", false, committed))),
            SaveOutcome::Saved
        );
        assert_eq!(draft.value("local.num_threads"), Some(&json!(8)));
        let next = draft.begin_save().unwrap();
        assert_eq!(next.revision, "r2");
        assert_eq!(
            Value::Object(next.fields),
            json!({"inject.prefer": "wtype", "history.save_audio": false})
        );
        assert_eq!(
            draft.finish_save(request.id, Ok(saved("stale", true, defaults()))),
            SaveOutcome::Ignored
        );
        assert!(draft.is_saving());
        assert_eq!(draft.revision(), "r2");
    }

    #[test]
    fn rejected_save_keeps_draft_and_active_settings_and_exposes_reason() {
        let mut draft = ConfigDraft::from_config(defaults()).unwrap();
        draft.update_apply(&apply("idle", "r1", None, None));
        draft.edit("hotkey.key", json!("KEY_INVALID"));
        let request = draft.begin_save().unwrap();
        draft.edit("audio.cues", json!(true));
        let reason = "hotkey.key: unknown evdev key";
        let rejected = error(400, json!({"error": reason}));
        assert_eq!(
            draft.finish_save(request.id, Err(rejected)),
            SaveOutcome::Rejected
        );
        assert_eq!(draft.save_error(), Some(reason));
        assert_eq!(draft.revision(), "r1");
        assert_eq!(draft.active_revision(), Some("r1"));
        assert_eq!(draft.apply_state(), ApplyState::Applied);
        let retry = draft.begin_save().unwrap();
        assert_eq!(
            Value::Object(retry.fields),
            json!({"hotkey.key": "KEY_INVALID", "audio.cues": true})
        );
    }

    #[test]
    fn conflict_can_adopt_current_fields_or_retry_with_explicit_overwrite() {
        for resolution in [
            ConflictResolution::UseCurrent,
            ConflictResolution::Overwrite,
        ] {
            let mut draft = ConfigDraft::from_config(defaults()).unwrap();
            draft.edit("inject.prefer", json!("copy"));
            draft.edit("audio.cues", json!(true));
            let request = draft.begin_save().unwrap();
            let mut current = defaults();
            current["inject"]["prefer"] = json!("clipboard");
            current["local"]["num_threads"] = json!(8);
            let response = json!({
                "error": "configuration changed",
                "revision": "r2",
                "config": current,
                "conflicts": ["inject.prefer"]
            });
            assert_eq!(
                draft.finish_save(request.id, Err(error(409, response))),
                SaveOutcome::Conflict
            );
            assert_eq!(draft.value("inject.prefer"), Some(&json!("copy")));
            assert_eq!(draft.revision(), "r1");
            let conflict = draft.conflict().unwrap();
            assert_eq!(conflict.revision, "r2");
            assert_eq!(conflict.fields, ["inject.prefer"]);
            assert_eq!(conflict.value("inject.prefer"), Some(&json!("clipboard")));
            assert!(draft.begin_save().is_none());
            assert!(draft.resolve_conflict(resolution));
            assert!(draft.conflict().is_none());
            assert_eq!(draft.value("local.num_threads"), Some(&json!(8)));
            let retry = draft.begin_save().unwrap();
            assert_eq!(retry.revision, "r2");
            let expected = match resolution {
                ConflictResolution::UseCurrent => json!({"audio.cues": true}),
                ConflictResolution::Overwrite => {
                    json!({"inject.prefer": "copy", "audio.cues": true})
                }
            };
            assert_eq!(Value::Object(retry.fields), expected);
        }
    }

    #[test]
    fn conflict_rebase_surfaces_concurrent_changes_to_new_edits_and_masks_secrets() {
        let mut draft = ConfigDraft::from_config(defaults()).unwrap();
        draft.edit("inject.prefer", json!("copy"));
        let request = draft.begin_save().unwrap();
        draft.edit("local.num_threads", json!(6));
        draft.edit("cloud.api_key", json!("replacement"));
        let mut current = defaults();
        current["inject"]["prefer"] = json!("clipboard");
        current["local"]["num_threads"] = json!(8);
        let response = json!({
            "error": "configuration changed",
            "revision": "r2",
            "config": current,
            "conflicts": ["inject.prefer"]
        });
        assert_eq!(
            draft.finish_save(request.id, Err(error(409, response))),
            SaveOutcome::Conflict
        );
        let conflict = draft.conflict().unwrap();
        assert!(
            conflict
                .fields
                .iter()
                .any(|path| path == "local.num_threads")
        );
        assert!(conflict.fields.iter().any(|path| path == "cloud.api_key"));
        assert_eq!(conflict.value("cloud.api_key"), None);
        assert_eq!(conflict.secret_is_set("cloud.api_key"), Some(true));
        assert!(draft.resolve_conflict(ConflictResolution::UseCurrent));
        assert!(!draft.is_dirty());
    }

    #[test]
    fn saved_revision_waits_for_apply_and_failure_preserves_active_revision() {
        let mut draft = ConfigDraft::from_config(defaults()).unwrap();
        draft.update_apply(&apply("idle", "r1", None, None));
        draft.edit("asr.streaming_backend", json!("local-offline"));
        let request = draft.begin_save().unwrap();
        let mut committed = defaults();
        committed["asr"]["streaming_backend"] = json!("local-offline");
        draft.finish_save(request.id, Ok(saved("r2", true, committed)));
        assert_eq!(draft.revision(), "r2");
        assert_eq!(draft.active_revision(), Some("r1"));
        assert_eq!(draft.apply_state(), ApplyState::Pending);
        assert_eq!(draft.apply_revision(), Some("r2"));
        draft.update_apply(&apply("queued", "r1", Some("r2"), None));
        assert_eq!(draft.apply_state(), ApplyState::Queued);
        assert_eq!(draft.apply_revision(), None);
        draft.update_apply(&apply("loading", "r1", Some("r2"), None));
        assert_eq!(draft.apply_state(), ApplyState::Loading);
        draft.update_apply(&apply("failed", "r1", Some("r2"), Some("missing model")));
        assert_eq!(
            draft.apply_state(),
            ApplyState::Failed(Some("missing model"))
        );
        assert_eq!(draft.apply_revision(), Some("r2"));
        assert_eq!(draft.active_revision(), Some("r1"));
        assert_eq!(
            draft.value("asr.streaming_backend"),
            Some(&json!("local-offline"))
        );
        draft.update_apply(&apply("applied", "r2", Some("r2"), None));
        assert_eq!(draft.apply_state(), ApplyState::Applied);
        assert_eq!(draft.active_revision(), Some("r2"));
        assert_eq!(draft.apply_revision(), None);
    }

    #[test]
    fn restart_required_save_can_wait_before_runtime_status_arrives() {
        let mut draft = ConfigDraft::from_config(defaults()).unwrap();
        assert_eq!(draft.apply_state(), ApplyState::Unknown);
        draft.edit("asr.streaming_backend", json!("local-offline"));
        let request = draft.begin_save().unwrap();
        let mut committed = defaults();
        committed["asr"]["streaming_backend"] = json!("local-offline");
        draft.finish_save(request.id, Ok(saved("r2", true, committed)));
        assert_eq!(draft.active_revision(), None);
        assert_eq!(draft.apply_state(), ApplyState::Pending);
        assert_eq!(draft.apply_revision(), Some("r2"));
        draft.update_apply(&apply("idle", "r2", None, None));
        assert_eq!(draft.apply_state(), ApplyState::Applied);
        draft.update_apply(&Value::Null);
        assert_eq!(draft.apply_state(), ApplyState::Unknown);
    }

    #[test]
    fn an_older_apply_failure_does_not_fail_a_newer_save() {
        let mut draft = ConfigDraft::from_config(defaults()).unwrap();
        draft.update_apply(&apply("failed", "r0", Some("r-old"), Some("missing model")));
        assert_eq!(draft.apply_state(), ApplyState::Pending);
        assert_eq!(draft.apply_revision(), Some("r1"));
    }

    #[test]
    fn malformed_save_response_does_not_discard_a_draft() {
        let mut draft = ConfigDraft::from_config(defaults()).unwrap();
        draft.edit("audio.cues", json!(true));
        let request = draft.begin_save().unwrap();
        assert_eq!(
            draft.finish_save(request.id, Ok(json!({"ok": true, "revision": "r2"}))),
            SaveOutcome::InvalidResponse
        );
        assert_eq!(draft.revision(), "r1");
        assert!(!draft.is_saving());
        assert_eq!(draft.value("audio.cues"), Some(&json!(true)));
    }
}
