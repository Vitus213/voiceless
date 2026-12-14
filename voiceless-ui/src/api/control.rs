//! Dictation controls shared by the window, tray and `--ctl` mode.

use std::{fmt, time::Duration};

use serde_json::{Map, Value, json};

use super::client::{self, ApiError, ConsoleClient};
use crate::data::{BUS_NAME, INTERFACE, OBJECT_PATH};

const BUS_TIMEOUT: Duration = Duration::from_secs(20);
const USAGE: &str = "usage: voiceless-ui --ctl (toggle|start) [--mode MODE] or \
                     voiceless-ui --ctl (stop|cancel|pause|resume|repaste|status)";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Toggle(Option<String>),
    Start(Option<String>),
    Stop,
    Cancel,
    Pause,
    Resume,
    Repaste,
    Status,
}

/// The runtime instance for a mutation, and the session for stop or cancel.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Scope<'a> {
    pub runtime_id: Option<&'a str>,
    pub session_id: Option<u64>,
}

#[derive(Debug)]
pub enum ControlError {
    Usage,
    DaemonUnavailable,
    Console(ApiError),
    Runtime(String),
}

impl fmt::Display for ControlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Usage => f.write_str(USAGE),
            Self::DaemonUnavailable => f.write_str("the daemon is not running"),
            Self::Console(error) => fmt::Display::fmt(error, f),
            Self::Runtime(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for ControlError {}

/// Parse only the arguments following `--ctl`.
pub fn parse_args(args: &[String]) -> Result<Action, ControlError> {
    let (action, mode) = match args {
        [action] => (action.as_str(), None),
        [action, flag, mode]
            if matches!(action.as_str(), "toggle" | "start")
                && flag == "--mode"
                && !mode.starts_with('-') =>
        {
            (action.as_str(), Some(mode.clone()))
        }
        _ => return Err(ControlError::Usage),
    };
    Ok(match action {
        "toggle" => Action::Toggle(mode),
        "start" => Action::Start(mode),
        "stop" => Action::Stop,
        "cancel" => Action::Cancel,
        "pause" => Action::Pause,
        "resume" => Action::Resume,
        "repaste" => Action::Repaste,
        "status" => Action::Status,
        _ => return Err(ControlError::Usage),
    })
}

/// Execute one control on a worker thread. `None` selects the D-Bus fallback
/// when the console is disabled. An HTTP error ends the action because the
/// runtime may already have executed it.
///
/// Success carries `ok: true` with the state for status, or the outcome for a
/// mutation. Status and pause/resume also report `paused`.
pub fn execute(
    console: Option<&ConsoleClient>,
    action: Action,
    scope: Scope<'_>,
) -> Result<Value, ControlError> {
    if scope.session_id.is_some() && !matches!(action, Action::Stop | Action::Cancel) {
        return Err(ControlError::Runtime(
            "a session ID can only be used to stop or cancel".to_owned(),
        ));
    }
    if scope.runtime_id.is_some() && matches!(action, Action::Status) {
        return Err(ControlError::Runtime(
            "status reads the current runtime without a scope".to_owned(),
        ));
    }
    match console {
        Some(console) => execute_http(console, action, scope),
        None => execute_bus(action, scope),
    }
}

fn execute_http(
    console: &ConsoleClient,
    action: Action,
    scope: Scope<'_>,
) -> Result<Value, ControlError> {
    let (path, mode, paused) = match action {
        Action::Toggle(mode) => ("/api/session/toggle", mode, None),
        Action::Start(mode) => ("/api/session/start", mode, None),
        Action::Stop => ("/api/session/stop", None, None),
        Action::Cancel => ("/api/session/cancel", None, None),
        Action::Pause => ("/api/session/pause", None, Some(true)),
        Action::Resume => ("/api/session/pause", None, Some(false)),
        Action::Repaste => ("/api/session/repaste", None, None),
        Action::Status => {
            let mut reply: Value = console.get("/api/status").map_err(ControlError::Console)?;
            if !reply["state"].is_string() {
                return Err(ControlError::Runtime(
                    "the runtime did not report a state".to_owned(),
                ));
            }
            reply["ok"] = Value::Bool(true);
            return Ok(reply);
        }
    };

    let mut body = Map::new();
    if let Some(mode) = mode {
        body.insert("mode".to_owned(), Value::String(mode));
    }
    if let Some(paused) = paused {
        body.insert("paused".to_owned(), Value::Bool(paused));
    }
    if let Some(id) = scope.runtime_id {
        body.insert("runtime_id".to_owned(), Value::String(id.to_owned()));
    }
    if let Some(id) = scope.session_id {
        body.insert("session_id".to_owned(), Value::from(id));
    }
    let mut reply: Value = console
        .post(path, Some(&Value::Object(body)))
        .map_err(ControlError::Console)?;
    if reply["ok"] != true {
        return Err(ControlError::Runtime(
            reply["error"]
                .as_str()
                .unwrap_or("the runtime did not acknowledge the action")
                .to_owned(),
        ));
    }
    if let Some(paused) = paused {
        // The HTTP endpoint uses the generic command outcome for pause/resume.
        reply["outcome"] = Value::from(if paused { "paused" } else { "resumed" });
        reply["paused"] = Value::Bool(paused);
    }
    Ok(reply)
}

fn execute_bus(action: Action, scope: Scope<'_>) -> Result<Value, ControlError> {
    if scope.runtime_id.is_some() {
        return Err(ControlError::Runtime(
            "D-Bus cannot verify the runtime ID for this action".to_owned(),
        ));
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| ControlError::Runtime(format!("cannot start D-Bus client: {error}")))?;
    runtime.block_on(async {
        tokio::time::timeout(BUS_TIMEOUT, async {
            let connection = zbus::Connection::session().await.map_err(|error| {
                ControlError::Runtime(format!(
                    "the daemon is not running or cannot be reached over the session bus: {error}"
                ))
            })?;
            call_controller(&connection, action, scope.session_id)
                .await
                .map_err(bus_error)
        })
        .await
        .map_err(|_| ControlError::Runtime("the daemon did not answer over D-Bus".to_owned()))?
    })
}

async fn call_controller(
    connection: &zbus::Connection,
    action: Action,
    session_id: Option<u64>,
) -> zbus::Result<Value> {
    let proxy = zbus::Proxy::new(connection, BUS_NAME, OBJECT_PATH, INTERFACE).await?;
    let outcome: String = match (action, session_id) {
        (Action::Status, _) => {
            let state: String = proxy.call("Status", &()).await?;
            let paused: bool = proxy.call("Paused", &()).await?;
            return Ok(json!({"ok": true, "state": state, "paused": paused}));
        }
        (Action::Toggle(mode), _) => {
            proxy
                .call("Toggle", &(mode.as_deref().unwrap_or(""),))
                .await?
        }
        (Action::Start(mode), _) => {
            proxy
                .call("Start", &(mode.as_deref().unwrap_or(""),))
                .await?
        }
        (Action::Stop, Some(id)) => {
            proxy.call::<_, _, ()>("StopSession", &(id,)).await?;
            return Ok(json!({"ok": true, "outcome": "stopping", "session_id": id}));
        }
        (Action::Cancel, Some(id)) => {
            proxy.call::<_, _, ()>("CancelSession", &(id,)).await?;
            return Ok(json!({"ok": true, "outcome": "cancelled", "session_id": id}));
        }
        (Action::Stop, None) => proxy.call("Stop", &()).await?,
        (Action::Cancel, None) => proxy.call("Cancel", &()).await?,
        (Action::Repaste, _) => proxy.call("Repaste", &()).await?,
        (action @ (Action::Pause | Action::Resume), _) => {
            let paused = matches!(action, Action::Pause);
            let outcome: String = proxy.call("SetPaused", &(paused,)).await?;
            return Ok(json!({"ok": true, "outcome": outcome, "paused": paused}));
        }
    };
    Ok(json!({"ok": true, "outcome": outcome}))
}

fn bus_error(error: zbus::Error) -> ControlError {
    match error {
        zbus::Error::MethodError(name, _, _)
            if matches!(
                name.as_str(),
                "org.freedesktop.DBus.Error.ServiceUnknown"
                    | "org.freedesktop.DBus.Error.NameHasNoOwner"
            ) =>
        {
            ControlError::DaemonUnavailable
        }
        zbus::Error::MethodError(_, Some(message), _) => ControlError::Runtime(message),
        error => ControlError::Runtime(error.to_string()),
    }
}

/// Print one JSON object to stdout. Exit 0 for success, 1 for a daemon or
/// transport error, and 2 for invalid arguments.
pub fn run_cli(args: &[String]) -> i32 {
    let (code, reply) = cli_result(args, |action| {
        let console = client::connect().map_err(|error| {
            let reason = if crate::data::query_controller_string("Status").is_some() {
                error.to_string()
            } else {
                format!("the daemon is not running or cannot be reached: {error}")
            };
            ControlError::Runtime(reason)
        })?;
        execute(console.as_ref(), action, Scope::default())
    });
    println!("{reply}");
    code
}

fn cli_result(
    args: &[String],
    dispatch: impl FnOnce(Action) -> Result<Value, ControlError>,
) -> (i32, Value) {
    match parse_args(args).and_then(dispatch) {
        Ok(reply) => (0, reply),
        Err(error) => {
            let code = if matches!(error, ControlError::Usage) {
                2
            } else {
                1
            };
            (code, json!({"ok": false, "error": error.to_string()}))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::client::{Endpoint, Method, Request, Response, Stream, Transport};
    use std::sync::Arc;

    fn args(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).to_owned()).collect()
    }

    #[test]
    fn parses_the_eight_actions_and_optional_mode() {
        for (name, expected) in [
            ("toggle", Action::Toggle(None)),
            ("start", Action::Start(None)),
            ("stop", Action::Stop),
            ("cancel", Action::Cancel),
            ("pause", Action::Pause),
            ("resume", Action::Resume),
            ("repaste", Action::Repaste),
            ("status", Action::Status),
        ] {
            assert_eq!(parse_args(&args(&[name])).unwrap(), expected);
        }
        assert_eq!(
            parse_args(&args(&["start", "--mode", "Meeting Notes"])).unwrap(),
            Action::Start(Some("Meeting Notes".to_owned())),
        );
        assert_eq!(
            parse_args(&args(&["toggle", "--mode", ""])).unwrap(),
            Action::Toggle(Some(String::new())),
        );
    }

    #[test]
    fn rejects_incomplete_or_extra_arguments() {
        for words in [
            &[][..],
            &["watch"],
            &["STATUS"],
            &["--mode", "quick", "start"],
            &["start", "--mode"],
            &["start", "--mode", "--tray"],
            &["start", "--mode=quick"],
            &["start", "--mode", "quick", "--mode", "other"],
            &["stop", "--mode", "quick"],
            &["cancel", "unexpected"],
            &["status", "--summary-json"],
        ] {
            let (code, body) = cli_result(&args(words), |_| panic!("invalid input was dispatched"));
            assert_eq!(code, 2, "{words:?}");
            assert_eq!(body["ok"], false);
            assert!(body["error"].as_str().unwrap().contains("--ctl"));
        }
    }

    #[test]
    fn cli_returns_one_json_line_and_nonzero_when_daemon_is_down() {
        let (code, body) = cli_result(&args(&["toggle"]), |action| {
            assert_eq!(action, Action::Toggle(None));
            Err(ControlError::DaemonUnavailable)
        });
        assert_eq!(code, 1);
        assert_eq!(
            body,
            json!({"ok": false, "error": "the daemon is not running"}),
        );
        assert_eq!(body.to_string().lines().count(), 1);

        let (code, body) = cli_result(&args(&["pause"]), |_| {
            Ok(json!({"ok": true, "paused": true, "outcome": "paused"}))
        });
        assert_eq!(code, 0);
        assert_eq!(body["ok"], true);
        assert_eq!(body["paused"], true);
    }

    struct ExpectedRequest {
        method: Method,
        path: &'static str,
        body: Option<Value>,
        response: Response,
    }

    impl Transport for ExpectedRequest {
        fn send(&self, request: &Request) -> Result<Response, ApiError> {
            assert_eq!(request.method, self.method);
            assert_eq!(request.url, format!("http://127.0.0.1:8790{}", self.path));
            assert_eq!(request.header("x-voiceless-token"), Some("test-token"));
            assert_eq!(
                request
                    .body
                    .as_deref()
                    .map(|body| serde_json::from_str::<Value>(body).unwrap()),
                self.body,
            );
            Ok(self.response.clone())
        }

        fn stream(&self, _request: &Request) -> Result<Stream, ApiError> {
            panic!("controls never open an event stream");
        }
    }

    fn console(request: ExpectedRequest) -> ConsoleClient {
        ConsoleClient::new(
            Endpoint {
                base: "http://127.0.0.1:8790".to_owned(),
                token: "test-token".to_owned(),
            },
            Arc::new(request),
        )
    }

    #[test]
    fn posts_runtime_actions_with_the_expected_scope_and_payload() {
        let instance = Scope {
            runtime_id: Some("live"),
            session_id: None,
        };
        let session = Scope {
            session_id: Some(7),
            ..instance
        };
        for (action, scope, path, body, paused) in [
            (
                Action::Toggle(None),
                Scope::default(),
                "/api/session/toggle",
                json!({}),
                None,
            ),
            (
                Action::Start(Some("quick".to_owned())),
                instance,
                "/api/session/start",
                json!({"runtime_id": "live", "mode": "quick"}),
                None,
            ),
            (
                Action::Stop,
                session,
                "/api/session/stop",
                json!({"runtime_id": "live", "session_id": 7}),
                None,
            ),
            (
                Action::Cancel,
                session,
                "/api/session/cancel",
                json!({"runtime_id": "live", "session_id": 7}),
                None,
            ),
            (
                Action::Pause,
                instance,
                "/api/session/pause",
                json!({"runtime_id": "live", "paused": true}),
                Some(true),
            ),
            (
                Action::Resume,
                Scope::default(),
                "/api/session/pause",
                json!({"paused": false}),
                Some(false),
            ),
            (
                Action::Repaste,
                Scope::default(),
                "/api/session/repaste",
                json!({}),
                None,
            ),
        ] {
            let wire_reply = json!({"ok": true, "outcome": "cancelled", "session_id": null});
            let client = console(ExpectedRequest {
                method: Method::Post,
                path,
                body: Some(body),
                response: Response::json(200, wire_reply.clone()),
            });
            let reply = execute(Some(&client), action, scope).unwrap();
            if let Some(paused) = paused {
                assert_eq!(reply["ok"], true);
                assert_eq!(reply["paused"], paused);
                assert_eq!(reply["outcome"], if paused { "paused" } else { "resumed" });
            } else {
                assert_eq!(reply, wire_reply);
            }
        }
    }

    #[test]
    fn status_keeps_the_runtime_snapshot_and_adds_ok() {
        let snapshot = json!({"state": "idle", "paused": true, "runtime_id": "live"});
        let client = console(ExpectedRequest {
            method: Method::Get,
            path: "/api/status",
            body: None,
            response: Response::json(200, snapshot),
        });
        assert_eq!(
            execute(Some(&client), Action::Status, Scope::default()).unwrap(),
            json!({"ok": true, "state": "idle", "paused": true, "runtime_id": "live"}),
        );
    }

    #[test]
    fn stale_or_unavailable_http_commands_report_the_daemons_error() {
        for (status, message) in [
            (409, "the runtime has restarted"),
            (503, "daemon not running"),
        ] {
            let client = console(ExpectedRequest {
                method: Method::Post,
                path: "/api/session/cancel",
                body: Some(json!({"runtime_id": "old", "session_id": 7})),
                response: Response::json(status, json!({"error": message})),
            });
            let scope = Scope {
                runtime_id: Some("old"),
                session_id: Some(7),
            };
            let (code, body) = cli_result(&args(&["cancel"]), |action| {
                execute(Some(&client), action, scope)
            });
            assert_eq!(code, 1);
            assert_eq!(body, json!({"ok": false, "error": message}));
        }
    }

    #[test]
    fn fallback_cannot_discard_runtime_scope() {
        let error = execute(
            None,
            Action::Cancel,
            Scope {
                runtime_id: Some("previous"),
                session_id: Some(7),
            },
        )
        .unwrap_err();
        assert!(error.to_string().contains("runtime ID"));
    }

    #[derive(Default)]
    struct TestController {
        paused: bool,
    }

    #[zbus::interface(name = "dev.voiceless.Daemon.Controller")]
    impl TestController {
        fn start(&self, mode: &str) -> String {
            mode.to_owned()
        }

        fn status(&self) -> String {
            "idle".to_owned()
        }

        fn paused(&self) -> bool {
            self.paused
        }

        fn set_paused(&mut self, paused: bool) -> String {
            self.paused = paused;
            if paused { "paused" } else { "resumed" }.to_owned()
        }

        fn cancel_session(&self, id: u64) -> zbus::fdo::Result<()> {
            if id == 7 {
                Ok(())
            } else {
                Err(zbus::fdo::Error::Failed(
                    "session is no longer active".to_owned(),
                ))
            }
        }
    }

    #[tokio::test]
    async fn dbus_controls_on_a_private_bus() {
        use std::io::{BufRead, BufReader};
        use std::process::{Child, Command, Stdio};

        struct PrivateBus(Child);
        impl Drop for PrivateBus {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }

        let mut bus = PrivateBus(
            Command::new("dbus-daemon")
                .arg(concat!(
                    "--config-file=",
                    env!("CARGO_MANIFEST_DIR"),
                    "/../frontend/e2e/fixtures/session.conf",
                ))
                .args(["--nofork", "--print-address=1"])
                .stdout(Stdio::piped())
                .spawn()
                .expect("start private test bus"),
        );
        let mut address = String::new();
        BufReader::new(bus.0.stdout.take().unwrap())
            .read_line(&mut address)
            .expect("read private test bus address");
        let client = zbus::connection::Builder::address(address.trim())
            .unwrap()
            .build()
            .await
            .unwrap();
        let missing = call_controller(&client, Action::Status, None)
            .await
            .unwrap_err();
        assert!(matches!(
            bus_error(missing),
            ControlError::DaemonUnavailable
        ));

        let server = zbus::connection::Builder::address(address.trim())
            .unwrap()
            .serve_at(OBJECT_PATH, TestController::default())
            .unwrap()
            .name(BUS_NAME)
            .unwrap()
            .build()
            .await
            .unwrap();

        let mode = Action::Start(Some("meeting notes".to_owned()));
        assert_eq!(
            call_controller(&client, mode, None).await.unwrap()["outcome"],
            "meeting notes",
        );
        let pause = call_controller(&client, Action::Pause, None).await.unwrap();
        assert_eq!(
            pause,
            json!({"ok": true, "outcome": "paused", "paused": true}),
        );
        let status = call_controller(&client, Action::Status, None)
            .await
            .unwrap();
        assert_eq!(status, json!({"ok": true, "state": "idle", "paused": true}));
        let cancelled = call_controller(&client, Action::Cancel, Some(7))
            .await
            .unwrap();
        assert_eq!(
            cancelled,
            json!({"ok": true, "outcome": "cancelled", "session_id": 7}),
        );
        let stale = call_controller(&client, Action::Cancel, Some(8))
            .await
            .unwrap_err();
        assert_eq!(bus_error(stale).to_string(), "session is no longer active");
        drop(server);
    }
}
