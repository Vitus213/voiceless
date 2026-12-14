//! HTTP settings, text preview, prompt and modes. Only masked configuration
//! leaves these endpoints, including the current values in a 409 response.

use std::sync::Arc;

use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use super::{ApiError, ApiResult, ConsoleState};
use crate::config::store::{Saved, UpdateError, STORE};
use crate::config::{TextConfig, SECRETS};
use crate::modes::{ModesError, ModesRepository};

/// Blank every credential and expose only its presence.
fn masked(mut value: Value) -> Value {
    for &(section, key) in SECRETS {
        let table = &mut value[section];
        let set = table[key].as_str().is_some_and(|secret| !secret.is_empty());
        table[key] = Value::String(String::new());
        table[format!("has_{key}")] = Value::Bool(set);
    }
    value
}

#[derive(Default, serde::Deserialize)]
pub(super) struct ConfigQuery {
    #[serde(default)]
    cloud_model_only: bool,
}

pub async fn get_config(
    State(state): State<Arc<ConsoleState>>,
    Query(query): Query<ConfigQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    super::blocking(move || {
        let private = (header::CACHE_CONTROL, "private, no-store");
        if query.cloud_model_only {
            let model = state.config()?.cloud.model;
            return Ok(([private], Json(json!({"cloud": {"model": model}}))).into_response());
        }
        let mut tag = String::new();
        let file = STORE.read(&state.config_path, |revision| {
            tag = format!("\"{revision}\"");
            headers
                .get_all(header::IF_NONE_MATCH)
                .iter()
                .filter_map(|h| h.to_str().ok())
                .any(|line| {
                    line.trim() == "*"
                        || line
                            .split(',')
                            .map(str::trim)
                            .any(|item| item.strip_prefix("W/").unwrap_or(item) == tag)
                })
        })?;
        let response = match file.config {
            Some(config) => {
                let mut value = masked(config);
                value["revision"] = Value::String(file.revision);
                Json(value).into_response()
            }
            None => StatusCode::NOT_MODIFIED.into_response(),
        };
        Ok(([(header::ETAG, tag.as_str()), private], response).into_response())
    })
    .await
}

/// Export the configured settings as reusable TOML without credentials.
pub async fn export_template(State(state): State<Arc<ConsoleState>>) -> ApiResult {
    let mut template = toml::Value::try_from(state.config()?).map_err(ApiError::internal)?;
    for (section, key) in SECRETS
        .iter()
        .copied()
        .chain([("processing", "api_key_env")])
    {
        if let Some(values) = template
            .get_mut(section)
            .and_then(toml::Value::as_table_mut)
        {
            values.remove(key);
        }
    }
    let text = toml::to_string_pretty(&template).map_err(ApiError::internal)?;
    Ok(Json(json!({"toml": text})))
}

impl From<UpdateError> for ApiError {
    fn from(error: UpdateError) -> Self {
        let status = match error {
            UpdateError::Invalid(_) => StatusCode::BAD_REQUEST,
            UpdateError::Conflict(_) => StatusCode::CONFLICT,
            UpdateError::Failed(_) => StatusCode::INTERNAL_SERVER_ERROR,
            UpdateError::Busy => StatusCode::SERVICE_UNAVAILABLE,
        };
        ApiError(status, error.to_string())
    }
}

async fn save(state: Arc<ConsoleState>, body: Value) -> Result<Saved, UpdateError> {
    tokio::task::spawn_blocking(move || STORE.save(&state.config_path, &body))
        .await
        .map_err(|error| UpdateError::Failed(error.to_string()))?
}

/// Legacy section patches return just the reload flag. Revision-aware
/// edits also return the saved snapshot or the current one on conflict.
pub async fn put_config(
    State(state): State<Arc<ConsoleState>>,
    Json(body): Json<Value>,
) -> Result<Response, ApiError> {
    let saved = match save(state, body).await {
        Ok(saved) => saved,
        Err(UpdateError::Conflict(conflict)) => {
            let mut answer = json!({
                "error": conflict.to_string(),
                "revision": conflict.current.revision,
                "conflicts": conflict.fields,
            });
            answer["config"] = masked(conflict.current.config);
            return Ok((StatusCode::CONFLICT, Json(answer)).into_response());
        }
        Err(error) => return Err(error.into()),
    };
    let mut answer = json!({ "ok": true, "restart_engine": saved.restart_engine });
    if let Some(file) = saved.file {
        answer["revision"] = Value::String(file.revision);
        answer["config"] = masked(file.config);
    }
    Ok(Json(answer).into_response())
}

/// `POST /api/text/preview` (console API "Config"): body `{"text",
/// "config"?}`; runs the `[text]` cleanup over `text` and answers
/// `{"ok": true, "text": cleaned}`. `config` is a `TextConfig` object
/// (missing fields default, unknown ones are rejected) so the page can
/// preview unsaved rules; absent or `null` uses the saved section. 400
/// when `config` does not deserialize or a regex rule does not compile
/// (the message quotes the pattern, which the page uses to highlight the
/// row), 500 if the saved config cannot be read. Nothing is written.
pub async fn preview(State(state): State<Arc<ConsoleState>>, Json(body): Json<Value>) -> ApiResult {
    let text = body["text"].as_str().unwrap_or_default();
    let app = state.config()?;
    let draft = body
        .get("config")
        .filter(|value| !value.is_null())
        .map(TextConfig::deserialize)
        .transpose()
        .map_err(ApiError::bad_request)?;
    let config = draft.as_ref().unwrap_or(&app.text);
    crate::text::vocabulary::validate(&config.scopes).map_err(ApiError::bad_request)?;
    let config =
        crate::text::vocabulary::effective(config, body["mode"].as_str(), body["project"].as_str());
    let cleaner = crate::text::TextCleaner::new(&config).map_err(ApiError::bad_request)?;
    Ok(Json(json!({
        "ok": true,
        "text": cleaner.clean(text),
        "recognition_bias": crate::text::vocabulary::recognition_bias(&app),
        "backend": app.asr.streaming_backend,
        "model": (app.asr.streaming_backend == "local-offline").then_some(app.local.model),
    })))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VocabularyImport {
    base: crate::text::vocabulary::Terms,
    incoming: crate::text::vocabulary::Terms,
}

pub async fn merge_vocabulary(Json(mut request): Json<VocabularyImport>) -> ApiResult {
    let report = request
        .base
        .import(request.incoming)
        .map_err(ApiError::bad_request)?;
    Ok(Json(json!({ "terms": request.base, "report": report })))
}

/// `GET /api/prompt` (console API "Modes"): `{"prompt", "model",
/// "provider"}` for the organize ("prompt-optimize") mode. `prompt` is
/// `[processing] prompt`, or the built-in optimize prompt when that is
/// blank, so the page always shows the template in effect. 500 if the
/// config cannot be read.
pub async fn get_prompt(State(state): State<Arc<ConsoleState>>) -> ApiResult {
    let config = state.config()?;
    let prompt = if config.processing.prompt.trim().is_empty() {
        crate::modes::builtin_prompt_optimize_prompt()
    } else {
        config.processing.prompt.clone()
    };
    Ok(Json(json!({
        "prompt": prompt,
        "model": config.processing.model,
        "provider": config.processing.provider,
    })))
}

/// `POST /api/prompt` (console API "Modes"): body `{"prompt": "…"}`,
/// written to `[processing] prompt` through the shared writer (comments
/// kept, the writers' lock held). 400 when `prompt` is not a string or the
/// result fails validation, 500 when the file cannot be read or written,
/// 503 while another writer holds it. Saving an empty string makes
/// `get_prompt` fall back to the built-in.
pub async fn save_prompt(
    State(state): State<Arc<ConsoleState>>,
    Json(mut body): Json<Value>,
) -> ApiResult {
    if !body["prompt"].is_string() {
        return Err(ApiError::bad_request("missing `prompt` string field"));
    }
    let mut patch = json!({ "processing": {} });
    patch["processing"]["prompt"] = body["prompt"].take();
    save(state, patch).await?;
    Ok(Json(json!({ "ok": true })))
}

/// Open `modes.json` (built-ins only, in memory, when the file does not
/// exist yet); 500 if it cannot be read or fails validation.
fn modes() -> Result<ModesRepository, ApiError> {
    ModesRepository::open(crate::stream::modes_path()).map_err(ApiError::internal)
}

/// `ModesError` → status: unknown id 404; editing/deleting a built-in or
/// a duplicate name 409; empty name 400; file errors 500.
fn mode_error(error: ModesError) -> ApiError {
    let status = match error {
        ModesError::NotFound(_) => StatusCode::NOT_FOUND,
        ModesError::BuiltinImmutable(_) | ModesError::DuplicateName(_) => StatusCode::CONFLICT,
        ModesError::EmptyName => StatusCode::BAD_REQUEST,
        ModesError::Read(..) | ModesError::Write(..) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    ApiError(status, error.to_string())
}

/// String field of a JSON body, `None` when absent or not a string.
fn field<'a>(body: &'a Value, name: &str) -> Option<&'a str> {
    body.get(name).and_then(Value::as_str)
}

/// `GET /api/modes` (console API "Modes"): every mode as
/// `[{"id","name","prompt","processing_label","builtin","sort_order"}]`
/// in repository order (the page sorts by `sort_order`). 500 if
/// `modes.json` is unreadable.
pub async fn list_modes() -> ApiResult {
    Ok(Json(
        serde_json::to_value(modes()?.list()).map_err(ApiError::internal)?,
    ))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutputPreview {
    text: String,
    #[serde(default)]
    mode: String,
    app_id: Option<String>,
    site: Option<String>,
    project: Option<String>,
    output: Option<crate::output::OutputConfig>,
    #[serde(default)]
    send_model: bool,
}

/// Preview uses the same pipeline as live dictation without capture or delivery.
pub async fn preview_output(
    State(state): State<Arc<ConsoleState>>,
    Json(request): Json<OutputPreview>,
) -> ApiResult {
    let mut config = state.config()?;
    if let Some(output) = request.output {
        output.validate().map_err(ApiError::bad_request)?;
        config.output = output;
    }
    let default = state
        .daemon
        .as_ref()
        .map_or("quick", |daemon| daemon.default_mode.as_str());
    let pipeline = crate::output::Pipeline::prepare(
        &config,
        &request.mode,
        default,
        crate::output::Context {
            app_id: request.app_id.as_deref(),
            app_source: Some("preview"),
            site: request.site.as_deref(),
            site_source: Some("preview"),
            project: request.project.as_deref(),
        },
    )
    .map_err(ApiError::bad_request)?;
    let result = pipeline.run(&request.text, true, request.send_model).await;
    serde_json::to_value(result)
        .map(Json)
        .map_err(ApiError::internal)
}

/// `POST /api/modes` (console API "Modes"): body `{"name", "prompt",
/// "processing_label"}` (missing strings default to empty) → the created
/// mode with its new id. 400 for an empty name, 409 for a duplicate name,
/// 500 on read/write errors.
pub async fn add_mode(Json(body): Json<Value>) -> ApiResult {
    let mode = modes()?
        .add(
            field(&body, "name").unwrap_or_default(),
            field(&body, "prompt").unwrap_or_default(),
            field(&body, "processing_label").unwrap_or_default(),
        )
        .map_err(mode_error)?;
    Ok(Json(
        serde_json::to_value(mode).map_err(ApiError::internal)?,
    ))
}

/// `PUT /api/modes/{id}` (console API "Modes"): any subset of `{"name",
/// "prompt", "processing_label"}`; absent fields are left as they were.
/// Returns the updated mode. 404 unknown id, 409 built-in or duplicate
/// name, 400 empty name, 500 on read/write errors.
pub async fn update_mode(UrlPath(id): UrlPath<String>, Json(body): Json<Value>) -> ApiResult {
    let mode = modes()?
        .update(
            &id,
            field(&body, "name"),
            field(&body, "prompt"),
            field(&body, "processing_label"),
        )
        .map_err(mode_error)?;
    Ok(Json(
        serde_json::to_value(mode).map_err(ApiError::internal)?,
    ))
}

/// `DELETE /api/modes/{id}` (console API "Modes"): `{"ok": true}`; 404
/// unknown id, 409 for a built-in, 500 on read/write errors.
pub async fn remove_mode(UrlPath(id): UrlPath<String>) -> ApiResult {
    modes()?.remove(&id).map_err(mode_error)?;
    Ok(Json(json!({ "ok": true })))
}

#[cfg(test)]
mod tests;
