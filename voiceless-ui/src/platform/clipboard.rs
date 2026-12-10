use std::io;

use gpui::App;

/// Publish the encoded PNG as an image on the system clipboard.
/// GPUI 0.2.2 offers only text MIME types to other apps on Linux and FreeBSD.
pub fn copy_png(cx: &mut App, bytes: Vec<u8>) -> impl Future<Output = io::Result<()>> + use<> {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        let compositor = cx.compositor_name();
        cx.background_executor()
            .spawn(async move { copy_png_on_linux(compositor, &bytes) })
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    {
        let image = gpui::Image::from_bytes(gpui::ImageFormat::Png, bytes);
        cx.write_to_clipboard(gpui::ClipboardItem::new_image(&image));
        std::future::ready(Ok(()))
    }
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn copy_png_on_linux(compositor: &str, bytes: &[u8]) -> io::Result<()> {
    use std::io::{ErrorKind, Write};
    use std::process::{Command, Stdio};

    let (command, args): (&str, &[&str]) = match compositor {
        "Wayland" => ("wl-copy", &["--type", "image/png"]),
        "X11" => ("xclip", &["-selection", "clipboard", "-t", "image/png"]),
        _ => {
            return Err(io::Error::new(
                ErrorKind::Unsupported,
                "No desktop clipboard is available",
            ));
        }
    };
    // Both helpers fork a selection owner. Avoid inheriting a captured pipe
    // that would keep the caller waiting until the clipboard is replaced.
    let mut child = Command::new(command)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| super::operation_error(command, error.kind(), error))?;
    let write = child
        .stdin
        .take()
        .expect("clipboard command has piped stdin")
        .write_all(bytes);
    let status = child.wait()?;
    if !status.success() {
        return Err(io::Error::other(format!("{command} exited with {status}")));
    }
    write
}
