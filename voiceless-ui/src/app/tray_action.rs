use std::time::{Duration, Instant};

use serde_json::Value;

use crate::api::{
    client,
    control::{self, Action, ControlError, Scope},
};
use crate::tray::TrayAction;

pub(super) fn dispatch(action: TrayAction) -> Result<bool, String> {
    let console = client::connect().ok().flatten();
    let send = |action, scope| control::execute(console.as_ref(), action, scope);
    let run = |action| {
        send(action, Scope::default())
            .map(|_| false)
            .map_err(|error| error.to_string())
    };
    match action {
        TrayAction::ToggleDictation => run(Action::Toggle(None)),
        TrayAction::SetPaused(true) => run(Action::Pause),
        TrayAction::SetPaused(false) => run(Action::Resume),
        TrayAction::Repaste => run(Action::Repaste),
        TrayAction::Quit | TrayAction::CancelAndQuit => {
            let status = match send(Action::Status, Scope::default()) {
                Ok(status) => status,
                Err(ControlError::DaemonUnavailable) => return Ok(true),
                Err(error) => return Err(error.to_string()),
            };
            if !active(&status) {
                return Ok(true);
            }
            if matches!(action, TrayAction::Quit) {
                return Err("听写正在进行，请在托盘菜单选择等待或取消".to_owned());
            }
            send(
                Action::Cancel,
                Scope {
                    runtime_id: status["runtime_id"].as_str(),
                    session_id: status["session_id"].as_u64(),
                },
            )
            .map_err(|error| error.to_string())?;
            let deadline = Instant::now() + Duration::from_secs(15);
            while Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(200));
                match send(Action::Status, Scope::default()) {
                    Ok(status) if !active(&status) => return Ok(true),
                    Ok(_) => {}
                    Err(ControlError::DaemonUnavailable) => return Ok(true),
                    Err(error) => return Err(error.to_string()),
                }
            }
            Err("守护进程仍在结束听写".to_owned())
        }
        _ => Ok(false),
    }
}

fn active(status: &Value) -> bool {
    matches!(status["state"].as_str(), Some("recording" | "stopping"))
}
