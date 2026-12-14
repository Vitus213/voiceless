//! Warm recognition engines. A resident daemon loads the configured local
//! model once and hands it to every session, so a hotkey press never waits
//! for a model load. One-shot `voiceless stream` runs load on demand.
//!
//! `daemon.rs` builds a `WarmEngine` at start-up (and again on an engine
//! reload) and lends it to each session through `stream::SessionEnv::warm`.
//! Sessions reuse a loaded model when their configuration matches. Managed
//! models are verified at load time so a warm session skips the payload hash.
//!
//! Every engine knows where its models really run: `WarmEngine::devices`
//! reports the facts the decoders read from their loaded models, so status
//! output never has to trust the configured device name.
//!
//! An engine also holds a lease on the models its configuration uses
//! (`models::ModelLeases`) for as long as it lives, so neither
//! `voiceless model remove` nor the console can delete them. A session
//! leases the models it may load the same way (`model_ids_for`).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::config::{AppConfig, LocalConfig};
use crate::local_asr::LocalStreamingRecognizer;
use crate::models::{installed_model_dir, lease_models, ModelLeases, GTCRN, PARAFORMER, VAD_MODEL};
use crate::offline_asr::{
    create_decoder, sense_voice, Decoder, EngineDevices, InferenceDevice, OfflineAsrError,
    OfflineFamily, OfflineOptions,
};

/// An engine kept loaded across sessions.
pub enum WarmEngine {
    /// `local-offline`: the GPU/CPU decoder plus the Silero VAD model.
    Offline {
        /// The `[local]` settings (with `[text].hotwords` merged) the
        /// decoder was built with; sessions compare against them before
        /// reusing it.
        local: LocalConfig,
        /// Shared decoder, cloned (`Arc`) into each session.
        recognizer: Arc<dyn Decoder>,
        /// Optional CPU decoder for live previews.
        preview: Option<Arc<dyn Decoder>>,
        /// Verified once at load; sessions skip the per-session hash check.
        vad_model: PathBuf,
        /// The models of this configuration, leased until the engine is
        /// dropped.
        leases: ModelLeases,
    },
    /// `local-streaming`: the loaded Paraformer model, without session state.
    Streaming {
        model_dir: Option<PathBuf>,
        recognizer: Arc<sherpa_onnx::OnlineRecognizer>,
        /// Fixed at load: `LocalStreamingRecognizer::load_model` creates the
        /// model on the CPU and Sherpa-ONNX has no device read-back.
        device: InferenceDevice,
        /// The models of this configuration, leased until the engine is
        /// dropped.
        leases: ModelLeases,
    },
}

impl WarmEngine {
    /// Load the engine the configured streaming backend needs, if it has a
    /// loadable model. Cloud backends have nothing to keep warm. The models
    /// of the configuration are leased before anything is read
    /// (`models::lease_models`) and stay leased for as long as the engine
    /// lives.
    ///
    /// Blocking: the model load runs synchronously on the caller's thread.
    /// Errors are human-readable (unknown, missing or corrupt model or VAD,
    /// unsupported model family, a device the engine cannot use, decoder
    /// construction failure).
    pub fn load(config: &AppConfig) -> Result<Option<Self>, String> {
        Self::load_reusing(config, None)
    }

    pub(crate) fn load_reusing(
        config: &AppConfig,
        warm: Option<&Self>,
    ) -> Result<Option<Self>, String> {
        let backend = config.asr.streaming_backend.as_str();
        match backend {
            "local-offline" => Self::load_offline(config.local_engine(), warm).map(Some),
            "local-streaming" => {
                let leases = lease_models(model_ids_for(config, backend));
                let model_dir = config.asr.local_model_dir.clone();
                let recognizer = load_streaming_model(model_dir.as_deref())?;
                Ok(Some(Self::Streaming {
                    model_dir,
                    recognizer,
                    device: InferenceDevice::sherpa_cpu(),
                    leases,
                }))
            }
            _ => Ok(None),
        }
    }

    pub(crate) fn load_offline(local: LocalConfig, warm: Option<&Self>) -> Result<Self, String> {
        // Leased before the integrity check and the load, so a
        // removal cannot slip in between.
        let leases = lease_models(offline_model_ids(&local));
        let OfflineDecoders {
            recognizer,
            preview,
            vad_model,
        } = OfflineModels::resolve(&local, warm)?
            .load(&local, None)
            .map_err(|error| error.to_string())?;
        Ok(Self::Offline {
            local,
            recognizer,
            preview,
            vad_model,
            leases,
        })
    }

    /// Called only for a successful candidate prepared from `previous`.
    pub(crate) fn shares_primary(&self, previous: &Self) -> bool {
        matches!((self, previous), (
            Self::Offline { local, recognizer, .. },
            Self::Offline { local: old, recognizer: prior, .. }
        ) if Arc::ptr_eq(recognizer, prior) || same_gguf(local, old))
    }

    pub(crate) fn matches_config(&self, config: &AppConfig) -> bool {
        match self {
            Self::Offline { local, .. } => {
                config.asr.streaming_backend == "local-offline" && *local == config.local_engine()
            }
            Self::Streaming { model_dir, .. } => {
                config.asr.streaming_backend == "local-streaming"
                    && model_dir == &config.asr.local_model_dir
            }
        }
    }

    /// SenseVoice uses the same automatic-language recognizer in both roles.
    fn sense_voice_for(&self, id: &str, threads: i32) -> Option<Arc<dyn Decoder>> {
        let Self::Offline {
            local,
            recognizer,
            preview,
            ..
        } = self
        else {
            return None;
        };
        if threads != local.num_threads {
            return None;
        }
        if id == local.model && local.device_name() == "cpu" {
            Some(recognizer.clone())
        } else if local.preview_model() == Some(id) {
            preview.clone()
        } else {
            None
        }
    }

    /// Return a ready decoder only when its run options already match.
    pub fn offline_for(&self, local: &LocalConfig) -> Option<(Arc<dyn Decoder>, PathBuf)> {
        let (source, path) = self.primary_source(local)?;
        match source {
            DecoderSource::Resident(decoder) => Some((decoder, path)),
            _ => None,
        }
    }

    fn primary_source(&self, local: &LocalConfig) -> Option<(DecoderSource, PathBuf)> {
        let Self::Offline {
            local: loaded,
            recognizer,
            vad_model,
            ..
        } = self
        else {
            return None;
        };
        let source = match OfflineFamily::for_model(&local.model).ok()? {
            OfflineFamily::SenseVoice if local.device_name() == "cpu" => {
                DecoderSource::Resident(self.sense_voice_for(&local.model, local.num_threads)?)
            }
            OfflineFamily::Gguf if same_gguf(local, loaded) => {
                if local.hotwords == loaded.hotwords {
                    DecoderSource::Resident(recognizer.clone())
                } else {
                    DecoderSource::Vocabulary(recognizer.clone())
                }
            }
            OfflineFamily::Qwen3Asr
                if local.model == loaded.model
                    && local.device_name() == loaded.device_name()
                    && local.num_threads == loaded.num_threads
                    && local.hotwords == loaded.hotwords =>
            {
                DecoderSource::Resident(recognizer.clone())
            }
            _ => return None,
        };
        Some((source, vad_model.clone()))
    }

    pub(crate) fn streaming_for(
        &self,
        directory: Option<&Path>,
    ) -> Option<LocalStreamingRecognizer> {
        match self {
            Self::Streaming {
                model_dir,
                recognizer,
                ..
            } if model_dir.as_deref() == directory => {
                Some(LocalStreamingRecognizer::from_model(Arc::clone(recognizer)))
            }
            _ => None,
        }
    }

    /// Ids of the models this engine's configuration keeps leased: the
    /// offline model, the VAD, the preview model and the speech denoiser,
    /// or the catalog's streaming model.
    pub fn model_ids(&self) -> Vec<String> {
        match self {
            Self::Offline { local, .. } => offline_model_ids(local),
            Self::Streaming {
                model_dir: None, ..
            } => vec![PARAFORMER.to_owned()],
            Self::Streaming { .. } => Vec::new(),
        }
    }

    /// The warm decoder and VAD model, for offline jobs (re-transcription,
    /// benchmarks) and the text cleanup config of the session. The third
    /// element is the VAD segment cap in seconds (`LocalConfig::segment_limit`).
    pub(crate) fn offline_decoder(&self) -> Option<(Arc<dyn Decoder>, PathBuf, f32)> {
        match self {
            Self::Offline {
                local,
                recognizer,
                vad_model,
                ..
            } => Some((recognizer.clone(), vad_model.clone(), local.segment_limit())),
            Self::Streaming { .. } => None,
        }
    }

    /// Where the loaded models run, as their engines reported them after
    /// the load: the primary decoder and, when previews use a separate
    /// model, that decoder. Read from the loaded models, never from the
    /// configuration, and not recomputed: cheap enough for status output.
    pub fn devices(&self) -> EngineDevices {
        match self {
            Self::Offline {
                recognizer,
                preview,
                ..
            } => EngineDevices::of_decoders(recognizer.as_ref(), preview.as_deref()),
            Self::Streaming { device, .. } => EngineDevices {
                primary: device.clone(),
                preview: None,
            },
        }
    }

    /// Human-readable `<model> on <device>` for status output and logs.
    /// The device is where the model really runs, not the request: `auto`
    /// shows the GPU it resolved to, or the CPU with the reason.
    pub fn describe(&self) -> String {
        match self {
            Self::Offline {
                local, recognizer, ..
            } => {
                format!("{} on {}", local.model, recognizer.device())
            }
            Self::Streaming {
                model_dir, device, ..
            } => {
                let source = model_dir
                    .as_ref()
                    .map_or_else(|| PARAFORMER.to_owned(), |dir| dir.display().to_string());
                format!("{source} on {device}")
            }
        }
    }
}

fn same_gguf(local: &LocalConfig, loaded: &LocalConfig) -> bool {
    local.model == loaded.model
        && matches!(
            OfflineFamily::for_model(&local.model),
            Ok(OfflineFamily::Gguf)
        )
        && local.device_name() == loaded.device_name()
}

/// The models an offline engine needs for `[local]`: the model, the VAD,
/// the preview model and, when `[local].denoise` is set, the speech
/// denoiser every session loads.
fn offline_model_ids(local: &LocalConfig) -> Vec<String> {
    let mut ids = vec![local.model.clone(), VAD_MODEL.to_owned()];
    ids.extend(local.preview_model().map(str::to_owned));
    if local.denoise {
        ids.push(GTCRN.to_owned());
    }
    ids
}

/// Ids of the models the engine of `backend` takes from the store for
/// `config`: the model, the VAD, the preview model and the speech denoiser
/// for `local-offline`; the catalog's streaming model for
/// `local-streaming` without `[asr].local_model_dir`. Empty for a cloud
/// backend or a directory the user named. Warm engines and sessions lease
/// them for as long as they run (`models::lease_models`), so nothing
/// deletes a model that is about to be loaded.
pub fn model_ids_for(config: &AppConfig, backend: &str) -> Vec<String> {
    match backend {
        "local-offline" => offline_model_ids(&config.local),
        "local-streaming" if config.asr.local_model_dir.is_none() => {
            vec![PARAFORMER.to_owned()]
        }
        _ => Vec::new(),
    }
}

pub(crate) fn load_streaming_model(
    directory: Option<&Path>,
) -> Result<Arc<sherpa_onnx::OnlineRecognizer>, String> {
    let managed;
    let directory = match directory {
        Some(path) => path,
        None => {
            managed = installed_model_dir(PARAFORMER)?;
            &managed
        }
    };
    LocalStreamingRecognizer::load_model(directory).map_err(|error| error.to_string())
}

/// Decoder options derived from `[local]`: compute provider (device),
/// thread count and hotwords. Shared by the warm load and cold sessions so
/// both build identical decoders.
pub fn offline_options(local: &LocalConfig) -> OfflineOptions {
    OfflineOptions {
        provider: local.device(),
        num_threads: local.num_threads,
        hotwords: local.hotwords.clone(),
    }
}

/// Resolve resident weights before verifying new payloads. Sessions create
/// native decoders on their worker after the file checks have passed.
enum DecoderSource {
    Resident(Arc<dyn Decoder>),
    Vocabulary(Arc<dyn Decoder>),
    Verified(PathBuf),
}

impl DecoderSource {
    fn load(
        self,
        local: &LocalConfig,
        create: impl FnOnce(&Path) -> Result<Arc<dyn Decoder>, OfflineAsrError>,
    ) -> Result<Arc<dyn Decoder>, OfflineAsrError> {
        match self {
            Self::Resident(decoder) => Ok(decoder),
            Self::Vocabulary(decoder) => decoder.with_vocabulary(&local.hotwords),
            Self::Verified(path) => create(&path),
        }
    }
}

pub(crate) struct OfflineModels {
    primary: DecoderSource,
    preview: Option<DecoderSource>,
    vad_model: PathBuf,
}

pub(crate) struct OfflineDecoders {
    pub recognizer: Arc<dyn Decoder>,
    pub preview: Option<Arc<dyn Decoder>>,
    pub vad_model: PathBuf,
}

impl OfflineModels {
    pub fn resolve(local: &LocalConfig, warm: Option<&WarmEngine>) -> Result<Self, String> {
        let (primary, vad_model) = match warm.and_then(|engine| engine.primary_source(local)) {
            Some(resident) => resident,
            None => (
                DecoderSource::Verified(installed_model_dir(&local.model)?),
                crate::models::installed_vad()?,
            ),
        };
        let preview = local
            .preview_model()
            .map(|id| {
                let resident =
                    warm.and_then(|engine| engine.sense_voice_for(id, local.num_threads));
                match resident {
                    Some(decoder) => Ok(DecoderSource::Resident(decoder)),
                    None => installed_model_dir(id).map(DecoderSource::Verified),
                }
            })
            .transpose()?;
        Ok(Self {
            primary,
            preview,
            vad_model,
        })
    }

    pub fn load(
        self,
        local: &LocalConfig,
        language: Option<&str>,
    ) -> Result<OfflineDecoders, OfflineAsrError> {
        let recognizer = self.primary.load(local, |path| match language {
            Some(_) => Ok(Arc::new(sense_voice(path, local.num_threads, language)?)),
            None => create_decoder(
                OfflineFamily::for_model(&local.model)?,
                path,
                &offline_options(local),
            ),
        })?;
        let preview = self
            .preview
            .map(|source| {
                source.load(local, |path| {
                    Ok(Arc::new(sense_voice(path, local.num_threads, None)?))
                })
            })
            .transpose()?;
        Ok(OfflineDecoders {
            recognizer,
            preview,
            vad_model: self.vad_model,
        })
    }
}
