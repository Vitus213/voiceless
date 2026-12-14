use std::collections::VecDeque;
use std::io::Seek;
use std::sync::{Arc, Mutex};

use axum::extract::{Extension, Path, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use time::OffsetDateTime;

use super::{blocking, ApiError, ApiResult, ConsoleState};
use crate::history::retention::{
    self, Applied, ExportFormat, RecoveryStore, RetentionError, RetentionPolicy,
};
use crate::history::{HistoryError, HistoryFilter};
use crate::transcription_jobs::{ImportRequest, ImportSource, RecognitionRequest, Transport};

// Only a snapshot actually issued by this console may be applied. Consume each
// handle once, including when the store requests a fresh confirmation.
#[derive(Clone, Default)]
struct Previews(Arc<Mutex<VecDeque<(String, String)>>>);

impl Previews {
    fn issue(&self, mut preview: retention::RetentionPreview) -> Result<Value, ApiError> {
        let handle = super::random_token();
        let mut tokens = self.0.lock().map_err(ApiError::internal)?;
        if tokens.len() == 64 {
            tokens.pop_front();
        }
        tokens.push_back((
            handle.clone(),
            std::mem::replace(&mut preview.snapshot, handle),
        ));
        Ok(json!(preview))
    }

    fn take(&self, handle: &str) -> Result<String, ApiError> {
        let mut tokens = self.0.lock().map_err(ApiError::internal)?;
        let index = tokens
            .iter()
            .position(|(key, _)| key == handle)
            .ok_or_else(|| ApiError::bad_request("preview again before confirming"))?;
        Ok(tokens.remove(index).expect("matched handle").1)
    }
}

pub(super) fn routes() -> Router<Arc<ConsoleState>> {
    Router::new()
        .route("/api/history/retention/preview", post(preview))
        .route("/api/history/retention/confirm", post(confirm))
        .route("/api/history/export", post(export))
        .route("/api/history/recovery", get(recovery))
        .route("/api/history/recovery/{id}/reopen", post(reopen))
        .layer(Extension(Previews::default()))
}

fn error(err: RetentionError) -> ApiError {
    match err {
        RetentionError::Policy(_)
        | RetentionError::Snapshot(_)
        | RetentionError::History(HistoryError::Filter(_)) => ApiError::bad_request(err),
        RetentionError::TooLarge { .. } => ApiError(StatusCode::PAYLOAD_TOO_LARGE, err.to_string()),
        _ => ApiError::internal(err),
    }
}

fn data_dir(state: &ConsoleState) -> &std::path::Path {
    state
        .store
        .path()
        .parent()
        .expect("history database has a directory")
}

fn area(state: &ConsoleState) -> RecoveryStore {
    RecoveryStore::new(data_dir(state).join("recovery"))
}

async fn preview(
    State(state): State<Arc<ConsoleState>>,
    Extension(handles): Extension<Previews>,
    Json(policy): Json<RetentionPolicy>,
) -> ApiResult {
    blocking(move || {
        let preview = retention::preview(
            &state.store,
            &area(&state),
            &policy,
            &data_dir(&state).join("audio"),
            OffsetDateTime::now_utc(),
        )
        .map_err(error)?;
        handles.issue(preview).map(Json)
    })
    .await
}

#[derive(Deserialize)]
struct Confirmation {
    snapshot: String,
}

async fn confirm(
    State(state): State<Arc<ConsoleState>>,
    Extension(handles): Extension<Previews>,
    Json(body): Json<Confirmation>,
) -> Result<Response, ApiError> {
    let snapshot = handles.take(&body.snapshot)?;
    blocking(move || {
        match retention::apply(&state.store, &area(&state), &snapshot, &data_dir(&state).join("audio"), OffsetDateTime::now_utc()).map_err(error)? {
            Applied::Removed(report) => Ok(Json(json!({"report": report})).into_response()),
            Applied::Changed(preview) => Ok((StatusCode::CONFLICT, Json(json!({"error": "selection changed; review again", "preview": handles.issue(preview)?}))).into_response()),
        }
    }).await
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ExportFilter {
    #[serde(flatten)]
    fields: HistoryFilter,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExportRequest {
    format: ExportFormat,
    #[serde(default)]
    include_audio: bool,
    #[serde(default)]
    filter: ExportFilter,
    ids: Option<Vec<String>>,
}

async fn export(
    State(state): State<Arc<ConsoleState>>,
    Json(body): Json<ExportRequest>,
) -> Result<Response, ApiError> {
    blocking(move || {
        // Finish the archive before committing HTTP headers, including on 413.
        let mut out = tempfile::spooled_tempfile(256 * 1024);
        let (name, media_type) = state
            .store
            .export_selection(
                &body.filter.fields,
                body.ids.as_deref(),
                body.format,
                body.include_audio,
                OffsetDateTime::now_utc(),
                &mut out,
            )
            .map_err(error)?;
        let length = out.stream_position().map_err(ApiError::internal)?;
        let content = match out.into_inner() {
            tempfile::SpooledData::InMemory(cursor) => axum::body::Body::from(cursor.into_inner()),
            tempfile::SpooledData::OnDisk(mut file) => {
                file.rewind().map_err(ApiError::internal)?;
                super::file_body(tokio::fs::File::from_std(file), length)
            }
        };
        Response::builder()
            .header(header::CONTENT_LENGTH, length)
            .header(header::CONTENT_TYPE, media_type)
            .header(header::CACHE_CONTROL, "no-store")
            .header(
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{name}\""),
            )
            .body(content)
            .map_err(ApiError::internal)
    })
    .await
}

async fn recovery(State(state): State<Arc<ConsoleState>>) -> ApiResult {
    blocking(move || Ok(Json(json!({"recordings": area(&state).list().map_err(ApiError::internal)?, "can_reopen": state.daemon.as_ref().is_some_and(|daemon| daemon.jobs.get().is_some())})))).await
}

async fn reopen(State(state): State<Arc<ConsoleState>>, Path(id): Path<String>) -> ApiResult {
    let queue = state.daemon()?.jobs.get().cloned().ok_or_else(|| {
        ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "transcription queue unavailable".into(),
        )
    })?;
    blocking(move || {
        let recovery = area(&state);
        let path = recovery
            .get(&id)
            .map_err(ApiError::internal)?
            .and_then(|entry| recovery.audio_path(&entry.id))
            .ok_or_else(|| {
                ApiError(
                    StatusCode::NOT_FOUND,
                    "recovery recording unavailable".into(),
                )
            })?;
        let id = queue
            .submit(ImportRequest {
                source: ImportSource::Path(path),
                name: Some(format!("{id}.wav")),
                recognition: RecognitionRequest {
                    model: state.config()?.local.model,
                    transport: Transport::Local,
                    language: None,
                    cloud_authorized: false,
                },
            })
            .map_err(ApiError::internal)?;
        Ok(Json(json!({"id": id})))
    })
    .await
}
