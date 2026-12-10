use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Default)]
pub struct RuntimeState {
    pub status: Option<Status>,
    pub default_mode: String,
    pub level: f32,
}

#[derive(Default, Deserialize, Serialize)]
pub struct Status {
    pub runtime_id: String,
    pub event_sequence: u64,
    pub state: String,
    pub mode: String,
    pub paused: bool,
    pub configured: bool,
    pub backend: String,
    pub session_id: Option<u64>,
    pub session: Option<Session>,
    pub fallback_backend: Option<String>,
    pub engine: Value,
    pub hotkey: Value,
    pub config_apply: Value,
    pub last_session: Value,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Session {
    pub id: u64,
    pub phase: String,
    pub purpose: Option<String>,
    pub practice: bool,
    pub config_revision: String,
    pub transcript: Option<Transcript>,
    pub injection: Value,
    pub error: Option<String>,
    pub backend_selection: Value,
    pub devices: Value,
    pub output: Value,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Transcript {
    pub confirmed_segments: Vec<String>,
    pub partial_text: String,
    pub authoritative_text: String,
    pub is_final: bool,
}

impl Transcript {
    pub fn display(&self) -> (String, &str) {
        if self.is_final {
            let text = if self.authoritative_text.is_empty() {
                let mut text = self.confirmed_segments.concat();
                text.push_str(&self.partial_text);
                text
            } else {
                self.authoritative_text.clone()
            };
            (text, "")
        } else {
            (self.confirmed_segments.concat(), &self.partial_text)
        }
    }
}

impl RuntimeState {
    pub fn disconnect(&mut self) {
        self.status = None;
        self.level = 0.0;
    }

    pub fn apply(&mut self, mut event: Value) -> bool {
        if event["type"] == "snapshot" {
            return self.snapshot(event);
        }
        let Some(status) = &mut self.status else {
            return false;
        };
        let Some(sequence) = event["event_sequence"].as_u64() else {
            return false;
        };
        if event["runtime_id"].as_str() != Some(&status.runtime_id)
            || sequence <= status.event_sequence
        {
            return false;
        }
        status.event_sequence = sequence;
        match event["type"].as_str() {
            Some("state") => {
                status.apply_state(&mut event);
                if status.state != "recording" {
                    self.level = 0.0;
                }
            }
            Some("paused") => {
                let Some(paused) = event["paused"].as_bool() else {
                    return false;
                };
                status.paused = paused;
            }
            Some("engine") => {
                status.configured = event["configured"].as_bool().unwrap_or(status.configured);
                status.backend = take_text(&mut event, "backend").unwrap_or_default();
                status.fallback_backend = take_text(&mut event, "fallback_backend");
                status.engine = take(&mut event, "engine");
                status.hotkey = take(&mut event, "hotkey");
                status.config_apply = take(&mut event, "config_apply");
            }
            Some("config-apply") => status.config_apply = take(&mut event, "config_apply"),
            Some("hotkey") => status.hotkey = take(&mut event, "hotkey"),
            Some("session") => status.last_session = event,
            Some("level")
                if status.session_id == event["session_id"].as_u64()
                    && status.state == "recording" =>
            {
                let Some(level) = event["rms"].as_f64() else {
                    return false;
                };
                self.level = level.clamp(0.0, 1.0) as f32;
            }
            _ => return status.apply_session(&mut event),
        }
        true
    }

    fn snapshot(&mut self, mut event: Value) -> bool {
        let Ok(next) = serde_json::from_value::<Status>(take(&mut event, "status")) else {
            return false;
        };
        if self.status.as_ref().is_some_and(|old| {
            next.runtime_id == old.runtime_id && next.event_sequence < old.event_sequence
        }) {
            return false;
        }
        self.default_mode = take_text(&mut event, "default_mode").unwrap_or_default();
        self.status = Some(next);
        self.level = 0.0;
        true
    }
}

impl Status {
    fn apply_state(&mut self, event: &mut Value) {
        let Some(state) = take_text(event, "state") else {
            return;
        };
        if let Some(mode) = take_text(event, "mode") {
            self.mode = mode;
        }
        let id = event["session_id"].as_u64();
        self.session_id = id.filter(|_| state != "idle");
        self.state = state;
        if let Some(id) = id {
            let session = self.session.get_or_insert_with(|| Session {
                id,
                ..Session::default()
            });
            if session.id != id {
                *session = Session {
                    id,
                    ..Session::default()
                };
            }
            session.purpose = take_text(event, "purpose").or_else(|| session.purpose.take());
            session.practice = event["practice"].as_bool().unwrap_or(session.practice);
            if let Some(revision) = take_text(event, "config_revision") {
                session.config_revision = revision;
            }
            if let Some(phase) = take_text(event, "phase") {
                session.phase = phase;
            }
            session.error = take_text(event, "error");
        }
    }

    fn apply_session(&mut self, event: &mut Value) -> bool {
        let Some(session) = &mut self.session else {
            return false;
        };
        if self.session_id != Some(session.id) || event["session_id"].as_u64() != Some(session.id) {
            return false;
        }
        match event["type"].as_str() {
            Some("ready") if self.state == "recording" => session.phase = "recording".to_owned(),
            Some("transcript") => {
                session.transcript = serde_json::from_value(take(event, "transcript")).ok();
            }
            Some("phase") => {
                session.phase = take_text(event, "phase").unwrap_or_default();
                if session.phase == "no-speech" {
                    session.transcript = None;
                }
            }
            Some("output") => {
                session.output = take(event, "output");
                if let Some(mode) = session.output["selection"]["mode"].as_str() {
                    self.mode = mode.to_owned();
                }
            }
            Some("backend-selected") => {
                session.backend_selection = take(event, "backend_selection")
            }
            Some("devices-loaded") => session.devices = take(event, "devices"),
            Some("finalized") => {
                session.phase = "completed".to_owned();
                session.injection = take(event, "injection");
            }
            Some("cancelled") => {
                session.phase = "cancelled".to_owned();
                session.transcript = None;
            }
            Some("error") => {
                session.phase = "failed".to_owned();
                session.error = take_text(event, "message");
            }
            _ => return false,
        }
        true
    }
}

fn take(event: &mut Value, field: &str) -> Value {
    event
        .as_object_mut()
        .and_then(|fields| fields.remove(field))
        .unwrap_or_default()
}

fn take_text(event: &mut Value, field: &str) -> Option<String> {
    match take(event, field) {
        Value::String(text) => Some(text),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn snapshot(instance: &str, sequence: u64) -> Value {
        json!({
            "type": "snapshot", "default_mode": "quick", "status": {
                "runtime_id": instance, "event_sequence": sequence,
                "state": "idle", "mode": "quick", "paused": true,
                "backend": "local-offline", "configured": true,
                "engine": {"loaded": true, "devices": {"asr": "vulkan"}},
                "hotkey": {"key": "KEY_RIGHTALT"},
                "config_apply": {"state": "applied", "active_revision": "r1"},
                "last_session": null
            }
        })
    }

    fn event(instance: &str, sequence: u64, mut body: Value) -> Value {
        body["runtime_id"] = json!(instance);
        body["event_sequence"] = json!(sequence);
        body
    }

    #[test]
    fn a_reconnect_replaces_the_old_instance_and_discards_queued_events() {
        let mut state = RuntimeState::default();
        assert!(state.apply(snapshot("first", 13)));
        assert!(state.status.as_ref().unwrap().paused);
        assert!(!state.apply(event(
            "first",
            13,
            json!({"type": "paused", "paused": false})
        )));
        assert!(state.apply(event(
            "first",
            14,
            json!({
                "type": "state", "state": "recording", "mode": "quick", "session_id": 3,
                "phase": "preparing"
            })
        )));
        assert_eq!(state.status.as_ref().unwrap().session_id, Some(3));
        state.disconnect();
        assert!(state.status.is_none());
        assert!(!state.apply(event(
            "first",
            15,
            json!({"type": "paused", "paused": false})
        )));
        assert!(state.apply(snapshot("second", 0)));
        assert!(!state.apply(event(
            "first",
            15,
            json!({"type": "paused", "paused": false})
        )));
        let status = state.status.as_ref().unwrap();
        assert_eq!(status.runtime_id, "second");
        assert!(status.session.is_none());
        assert_eq!(status.state, "idle");
        assert!(status.paused);
    }

    #[test]
    fn session_and_engine_updates_match_the_snapshot_shape() {
        let mut state = RuntimeState::default();
        state.apply(snapshot("current", 5));
        for (sequence, body) in [
            (6, json!({"type": "paused", "paused": false})),
            (
                7,
                json!({"type": "state", "state": "recording", "mode": "quick", "phase": "preparing", "session_id": 4}),
            ),
            (8, json!({"type": "ready", "session_id": 4})),
            (9, json!({"type": "level", "rms": 0.25, "session_id": 4})),
            (
                10,
                json!({"type": "transcript", "session_id": 4, "transcript": {"confirmed_segments": ["你好"], "partial_text": "世界"}}),
            ),
            (
                11,
                json!({"type": "backend-selected", "session_id": 4, "backend_selection": {"selected": "local-offline"}}),
            ),
            (
                12,
                json!({"type": "devices-loaded", "session_id": 4, "devices": {"asr": "vulkan"}}),
            ),
            (
                13,
                json!({"type": "phase", "session_id": 4, "phase": "delivering"}),
            ),
            (
                14,
                json!({"type": "finalized", "session_id": 4, "injection": {"ok": true, "method": "clipboard"}}),
            ),
            (
                15,
                json!({"type": "state", "state": "idle", "mode": "quick", "phase": "completed", "session_id": 4}),
            ),
            (
                16,
                json!({"type": "session", "backend": "local-offline", "chars": 4, "stop_to_final_ms": 16}),
            ),
            (
                17,
                json!({"type": "hotkey", "hotkey": {"key": "KEY_LEFTALT"}}),
            ),
            (
                18,
                json!({"type": "config-apply", "config_apply": {"state": "failed", "error": "missing model"}}),
            ),
        ] {
            assert!(state.apply(event("current", sequence, body)));
            if sequence == 9 {
                assert_eq!(state.level, 0.25);
            }
        }
        let status = state.status.as_ref().unwrap();
        assert!(!status.paused);
        assert_eq!(status.engine["devices"]["asr"], "vulkan");
        assert_eq!(status.hotkey["key"], "KEY_LEFTALT");
        assert_eq!(status.config_apply["error"], "missing model");
        assert_eq!(status.last_session["stop_to_final_ms"], 16);
        assert_eq!(status.session_id, None);
        let session = status.session.as_ref().unwrap();
        assert_eq!(session.phase, "completed");
        assert_eq!(session.devices["asr"], "vulkan");
        assert_eq!(session.injection["method"], "clipboard");
        assert_eq!(
            session.transcript.as_ref().unwrap().confirmed_segments,
            ["你好"]
        );
        assert_eq!(state.level, 0.0);
    }
}
