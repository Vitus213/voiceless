use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;

use super::{blocking, library, ApiError, ConsoleState};
use crate::history::revisions::HistoryRevision;
use crate::history::HistoryRecord;

/// Relative to the console's authenticated /api router.
pub(super) fn routes() -> Router<Arc<ConsoleState>> {
    Router::new()
        .route("/records/{id}/revisions", get(list).post(correct))
        .route("/records/{id}/revisions/{revision}/adopt", post(adopt))
}

#[derive(Deserialize)]
struct DetailQuery {
    #[serde(default)]
    include_record: bool,
}

async fn list(
    State(state): State<Arc<ConsoleState>>,
    Path(id): Path<String>,
    Query(query): Query<DetailQuery>,
) -> Result<Response, ApiError> {
    #[derive(serde::Serialize)]
    struct Detail<'a> {
        #[serde(skip_serializing_if = "Option::is_none")]
        record: Option<library::Record<'a>>,
        revisions: Vec<HistoryRevision>,
    }
    blocking(move || {
        let (record, revisions) = state.store.record_with_revisions(&id)?;
        Ok(Json(Detail {
            record: query.include_record.then(|| library::record_json(&record)),
            revisions,
        })
        .into_response())
    })
    .await
}

fn changed((record, revision): (HistoryRecord, HistoryRevision)) -> Response {
    #[derive(serde::Serialize)]
    struct Change<'a> {
        record: library::Record<'a>,
        revision: HistoryRevision,
    }
    Json(Change {
        record: library::record_json(&record),
        revision,
    })
    .into_response()
}

#[derive(Deserialize)]
struct Correction {
    text: String,
    expected: String,
}

async fn correct(
    State(state): State<Arc<ConsoleState>>,
    Path(id): Path<String>,
    Json(input): Json<Correction>,
) -> Result<Response, ApiError> {
    if input.text.trim().is_empty() {
        return Err(ApiError::bad_request("corrected text is empty"));
    }
    library::check_record_id(&id)?;
    blocking(move || {
        Ok(changed(state.store.correct(
            &id,
            input.text,
            &input.expected,
        )?))
    })
    .await
}

#[derive(Deserialize)]
struct Confirmation {
    expected: String,
}

async fn adopt(
    State(state): State<Arc<ConsoleState>>,
    Path((id, revision)): Path<(String, String)>,
    Json(input): Json<Confirmation>,
) -> Result<Response, ApiError> {
    blocking(move || {
        Ok(changed(state.store.adopt_revision(
            &id,
            &revision,
            Some(&input.expected),
        )?))
    })
    .await
}
