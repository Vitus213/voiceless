//! Native desktop services used by the GPUI pages.

use std::fmt::Display;
use std::io::{self, ErrorKind};

pub mod audio;
mod clipboard;
mod files;
mod screenshot;

pub use audio::AudioPlayback;
pub use clipboard::copy_png;
pub use files::{pick_files, save_file, save_reader};
pub use screenshot::{SCREENSHOT_PORTAL_SUPPORTED, request_screenshot};

fn operation_error(action: &str, kind: ErrorKind, error: impl Display) -> io::Error {
    io::Error::new(kind, format!("{action}: {error}"))
}

fn require_portal_runtime(action: &str) -> io::Result<()> {
    // The portal and desktop D-Bus code share zbus with its Tokio feature
    // enabled. GPUI dispatches the portal's futures on the UI thread.
    if cfg!(any(target_os = "linux", target_os = "freebsd"))
        && tokio::runtime::Handle::try_current().is_err()
    {
        return Err(operation_error(
            action,
            ErrorKind::NotConnected,
            "the desktop portal needs a running Tokio runtime on the UI thread",
        ));
    }
    Ok(())
}
