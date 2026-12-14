//! Recognition catalog shared by the desktop model manager and task pickers.

use serde::Deserialize;
use serde_json::Value;

use super::client::{ApiError, ConsoleClient, encode_component};

#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct Model {
    pub id: String,
    name: String,
    pub kind: String,
    devices: Option<Vec<String>>,
    pub languages: Vec<String>,
    pub version: String,
    pub size_bytes: u64,
    pub license_status: String,
    pub installed: bool,
    pub installing: bool,
    pub progress: Option<f64>,
    pub error: Option<String>,
    pub imported: bool,
    pub in_use: bool,
}

impl Model {
    pub fn label(&self) -> &str {
        if self.name.is_empty() {
            &self.id
        } else {
            &self.name
        }
    }

    pub fn devices(&self) -> &[String] {
        self.devices.as_deref().unwrap_or_default()
    }

    pub fn offline(&self) -> bool {
        matches!(self.kind.as_str(), "gguf" | "sherpa")
    }

    pub fn runnable_offline(&self) -> bool {
        self.offline() && !self.devices().is_empty()
    }
}

pub fn list_models(console: &ConsoleClient) -> Result<Vec<Model>, ApiError> {
    console.get("/api/models")
}

pub fn installed_models(console: &ConsoleClient) -> Result<Vec<Model>, ApiError> {
    let mut models = list_models(console)?;
    // File and history pickers predate device reporting. An explicit empty
    // list means the current build cannot run this model.
    models
        .retain(|m| m.installed && m.offline() && m.devices.as_ref().is_none_or(|d| !d.is_empty()));
    Ok(models)
}

pub fn install_model(console: &ConsoleClient, id: &str) -> Result<Value, ApiError> {
    console.post(
        &format!("/api/models/{}/install", encode_component(id)),
        None,
    )
}

pub fn cloud_model(console: &ConsoleClient) -> Result<String, ApiError> {
    #[derive(Default, Deserialize)]
    struct Cloud {
        #[serde(default)]
        model: String,
    }
    #[derive(Deserialize)]
    struct Settings {
        #[serde(default)]
        cloud: Cloud,
    }
    Ok(console
        .get::<Settings>("/api/config?cloud_model_only=true")?
        .cloud
        .model)
}
