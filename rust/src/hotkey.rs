//! Shortcut configuration and events belong to the gateway. Only key codes,
//! modifier-only chord normalization and input listeners depend on the host.
use std::time::Instant;

#[cfg_attr(target_os = "linux", path = "desktop/linux_hotkey.rs")]
#[cfg_attr(not(target_os = "linux"), path = "desktop/native_hotkey.rs")]
mod platform;

pub use platform::parse_key;
pub(crate) use platform::{Binding, Listener};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Legacy,
    Hold,
    Toggle,
    Cancel,
    Raw,
    Repaste,
}

const ACTION_COUNT: usize = 6;
const ACTIONS: [Action; ACTION_COUNT] = [
    Action::Legacy,
    Action::Hold,
    Action::Toggle,
    Action::Cancel,
    Action::Raw,
    Action::Repaste,
];

impl Action {
    pub(crate) fn field(self) -> &'static str {
        match self {
            Self::Legacy => "key",
            Self::Hold => "hold_key",
            Self::Toggle => "toggle_key",
            Self::Cancel => "cancel_key",
            Self::Raw => "raw_key",
            Self::Repaste => "repaste_key",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Transition {
    Press { ctrl: bool },
    Release,
    Disconnected,
}

/// A configured chord transition timed at the input device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyEvent {
    pub(crate) action: Action,
    pub(crate) transition: Transition,
    pub(crate) at: Instant,
}

const CTRL: u8 = 1;
const ALT: u8 = 2;
const SHIFT: u8 = 4;
const SUPER: u8 = 8;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct KeyboardSupport {
    pub(crate) total: usize,
    counts: [usize; ACTION_COUNT],
}

impl KeyboardSupport {
    pub(crate) fn for_action(self, action: Action) -> usize {
        self.counts[action as usize]
    }
}

pub(crate) fn configured_keys(
    config: &crate::config::HotkeyConfig,
) -> [Option<&str>; ACTION_COUNT] {
    [
        config.key.as_deref(),
        config.hold_key.as_deref(),
        config.toggle_key.as_deref(),
        config.cancel_key.as_deref(),
        config.raw_key.as_deref(),
        config.repaste_key.as_deref(),
    ]
}

pub(crate) fn bindings(config: &crate::config::HotkeyConfig) -> Result<Vec<Binding>, String> {
    let mut bindings: Vec<Binding> = Vec::new();
    for (action, name) in ACTIONS.into_iter().zip(configured_keys(config)) {
        let Some(name) = name else { continue };
        let error = |error| format!("hotkey.{}: {error}", action.field());
        let (key, modifiers) = if action == Action::Legacy && !crate::config::is_chord(name) {
            (parse_key(name).map_err(error)?, None)
        } else {
            let mut parts = name.rsplit('+');
            let key = parse_key(parts.next().unwrap_or_default()).map_err(error)?;
            let modifiers = parse_modifiers(parts).map_err(error)?;
            #[cfg(target_os = "linux")]
            let (key, modifiers) = platform::chord(key, modifiers);
            (key, Some(modifiers))
        };
        // Native legacy shortcuts reserve plain and Ctrl. evdev observes
        // the physical key regardless of the other held modifiers.
        let legacy_overlap = cfg!(target_os = "linux") || matches!(modifiers, Some(0 | CTRL));
        if let Some(other) = bindings.iter().find(|other| {
            other.key == key
                && (other.modifiers == modifiers || (other.modifiers.is_none() && legacy_overlap))
        }) {
            return Err(format!(
                "hotkey.{} conflicts with hotkey.{} on {name}",
                action.field(),
                other.action.field()
            ));
        }
        bindings.push(Binding {
            action,
            key,
            modifiers,
        });
    }
    Ok(bindings)
}

fn parse_modifiers<'a>(parts: impl Iterator<Item = &'a str>) -> Result<u8, String> {
    let mut modifiers = 0;
    for part in parts {
        let bit = match part {
            "Ctrl" => CTRL,
            "Alt" => ALT,
            "Shift" => SHIFT,
            "Super" => SUPER,
            _ => return Err(format!("unknown modifier {part:?}")),
        };
        if modifiers & bit != 0 {
            return Err(format!("duplicate modifier {part}"));
        }
        modifiers |= bit;
    }
    Ok(modifiers)
}
