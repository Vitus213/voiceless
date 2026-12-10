use std::io::{self, ErrorKind};
use std::path::PathBuf;

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
use ashpd::{
    PortalError,
    desktop::{ResponseError, screenshot::Screenshot},
    url::Url,
};

use super::operation_error;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
use super::require_portal_runtime;

/// Whether this build can use the XDG Screenshot portal. Desktop support is
/// determined by the request; a given session may not have a backend.
pub const SCREENSHOT_PORTAL_SUPPORTED: bool = cfg!(any(target_os = "linux", target_os = "freebsd"));

/// Ask the desktop portal to take a screenshot with user interaction.
/// Returns the portal-owned local file path, or `None` if the user cancelled.
/// Await on the UI executor with its Tokio runtime entered.
pub async fn request_screenshot() -> io::Result<Option<PathBuf>> {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        require_portal_runtime("Take screenshot")?;
        // GPUI doesn't expose its portal parent handle. The portal permits
        // an empty handle and presents its own capture UI.
        let response = Screenshot::request()
            .interactive(true)
            .modal(false)
            .send()
            .await
            .and_then(|request| request.response());
        portal_result(response)?
            .map(|screenshot| local_screenshot_path(screenshot.uri()))
            .transpose()
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    {
        Err(operation_error(
            "Take screenshot",
            ErrorKind::Unsupported,
            "the XDG Screenshot portal is not available on this platform",
        ))
    }
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn local_screenshot_path(uri: &Url) -> io::Result<PathBuf> {
    uri.to_file_path().map_err(|()| {
        operation_error(
            "Take screenshot",
            ErrorKind::InvalidData,
            "the portal did not return a local file URI",
        )
    })
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn portal_result<T>(result: ashpd::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(
            ashpd::Error::Response(ResponseError::Cancelled)
            | ashpd::Error::Portal(PortalError::Cancelled(_)),
        ) => Ok(None),
        Err(error) => {
            let kind = match &error {
                ashpd::Error::PortalNotFound(_) => ErrorKind::NotFound,
                ashpd::Error::Portal(PortalError::NotAllowed(_)) => ErrorKind::PermissionDenied,
                _ => ErrorKind::Other,
            };
            Err(operation_error("Take screenshot", kind, error))
        }
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "freebsd")))]
mod tests {
    use super::*;

    #[test]
    fn screenshot_uses_the_decoded_local_path() {
        let uri = Url::parse("file:///tmp/screen%20capture%20%E4%BC%9A.png").unwrap();
        assert_eq!(
            local_screenshot_path(&uri).unwrap(),
            PathBuf::from("/tmp/screen capture 会.png")
        );
    }

    #[test]
    fn screenshot_never_resolves_network_results() {
        for uri in ["https://server/screen.png", "file://server/screen.png"] {
            let uri = Url::parse(uri).unwrap();
            assert_eq!(
                local_screenshot_path(&uri).unwrap_err().kind(),
                ErrorKind::InvalidData
            );
        }
    }

    #[test]
    fn screenshot_distinguishes_cancellation_from_backend_failure() {
        assert!(
            portal_result::<PathBuf>(Err(ashpd::Error::Response(ResponseError::Cancelled)))
                .unwrap()
                .is_none()
        );
        let error = portal_result::<PathBuf>(Err(ashpd::Error::Response(ResponseError::Other)))
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Other);
        let error = portal_result::<PathBuf>(Err(ashpd::Error::PortalNotFound(
            "org.freedesktop.portal.Screenshot".try_into().unwrap(),
        )))
        .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::NotFound);
    }
}
