//! The gateway consumes the same chord transitions from every desktop.

use super::{KeyEvent, KeyboardSupport};
use std::sync::Arc;

use tokio::sync::mpsc;

use crate::desktop::native as platform;
pub(crate) use crate::desktop::native_keys::Chord as Binding;

pub fn parse_key(name: &str) -> Result<u16, String> {
    platform::key_code(name).ok_or_else(|| format!("{name} is unavailable on this system"))
}

pub(crate) struct Listener {
    native: Option<platform::KeyListener>,
    support: KeyboardSupport,
    error: Option<String>,
    events: mpsc::Sender<KeyEvent>,
}

impl Listener {
    pub fn open(bindings: Arc<[Binding]>, events: mpsc::Sender<KeyEvent>) -> Self {
        let mut support = KeyboardSupport::default();
        let (native, error) = match platform::start_keys(bindings.clone(), events.clone()) {
            Ok(native) => {
                support.total = 1;
                for binding in bindings.iter() {
                    support.counts[binding.action as usize] = 1;
                }
                (Some(native), None)
            }
            Err(error) => (None, Some(error)),
        };
        Self {
            native,
            support,
            events,
            error,
        }
    }

    pub fn support(&self) -> KeyboardSupport {
        self.support
    }

    pub(crate) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn start(
        self,
        mut on_count: impl FnMut(KeyboardSupport) + Send + 'static,
    ) -> tokio::task::JoinHandle<()> {
        on_count(self.support);
        let Self { native, events, .. } = self;
        tokio::spawn(async move {
            events.closed().await;
            drop(native);
        })
    }
}
