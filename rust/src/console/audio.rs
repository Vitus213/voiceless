//! Playback reads only the requested bytes and stops when the client disconnects.
use axum::body::Body;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::Response;
use std::io;
use tokio::fs::File;
use tokio::io::AsyncSeekExt;

use super::ApiError;

pub(super) enum Source {
    History,
    Meeting,
}

/// Parse a single range into inclusive bounds. The history endpoint ignores
/// unsupported syntax, while meeting players also use suffix requests.
fn bounds(range: &str, size: u64, source: Source) -> Option<(u64, u64)> {
    let (from, to) = range.strip_prefix("bytes=")?.split_once('-')?;
    let last = size.saturating_sub(1);
    if from.is_empty() && matches!(source, Source::Meeting) {
        return Some((size.saturating_sub(to.parse().ok()?), last));
    }
    Some((
        from.parse().ok()?,
        if to.is_empty() {
            last
        } else {
            last.min(to.parse().ok()?)
        },
    ))
}

pub(super) async fn serve(
    mut file: File,
    headers: &HeaderMap,
    source: Source,
) -> Result<Response, ApiError> {
    let size = file.metadata().await.map_err(ApiError::internal)?.len();
    let mut response = Response::builder()
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_TYPE, "audio/wav")
        .header(header::CACHE_CONTROL, "private, no-store");
    let mut length = size;
    if let Some(range) = headers.get(header::RANGE) {
        let history = matches!(source, Source::History);
        match range.to_str().ok().and_then(|s| bounds(s, size, source)) {
            Some((start, end)) if start <= end && start < size => {
                if start != 0 {
                    file.seek(io::SeekFrom::Start(start))
                        .await
                        .map_err(ApiError::internal)?;
                }
                length = end - start + 1;
                response = response
                    .status(StatusCode::PARTIAL_CONTENT)
                    .header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{size}"));
            }
            None if history => {}
            _ => {
                return response
                    .status(StatusCode::RANGE_NOT_SATISFIABLE)
                    .header(header::CONTENT_RANGE, format!("bytes */{size}"))
                    .body(Body::empty())
                    .map_err(ApiError::internal)
            }
        }
    }
    response
        .header(header::CONTENT_LENGTH, length)
        .body(super::file_body(file, length))
        .map_err(ApiError::internal)
}
