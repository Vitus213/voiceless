use std::sync::Arc;

use voiceless::config::LocalConfig;
use voiceless::engine::WarmEngine;
use voiceless::offline_asr::{
    ComputeApi, ComputeDevice, Decoder, InferenceDevice, InferenceEngine,
};

struct Recognizer(InferenceDevice);

impl Decoder for Recognizer {
    fn decode(&self, _: &[f32], _: &str) -> String {
        unreachable!("selection must not run inference")
    }

    fn with_vocabulary(
        self: Arc<Self>,
        words: &[String],
    ) -> Result<Arc<dyn Decoder>, voiceless::offline_asr::OfflineAsrError> {
        assert_eq!(words, &["bad\0word"]);
        Err(voiceless::offline_asr::OfflineAsrError::EngineUnavailable(
            "invalid vocabulary".into(),
        ))
    }

    fn device(&self) -> &InferenceDevice {
        &self.0
    }
}

fn decoder() -> Arc<dyn Decoder> {
    Arc::new(Recognizer(InferenceDevice {
        requested: ComputeDevice::Cpu,
        engine: InferenceEngine::SherpaOnnx,
        api: ComputeApi::Cpu,
        backend: "cpu".into(),
        name: None,
        description: None,
        device_id: None,
        memory_bytes: 0,
        cpu_fallback: None,
    }))
}

#[test]
fn file_requests_share_primary_or_preview_only_with_compatible_settings() {
    let primary = decoder();
    let preview = decoder();
    let mut settings = LocalConfig {
        model: "qwen3-asr-0.6b-int8".into(),
        fast_preview: true,
        ..Default::default()
    };
    let engine = WarmEngine::Offline {
        local: settings.clone(),
        recognizer: primary.clone(),
        preview: Some(preview.clone()),
        vad_model: "verified-vad".into(),
        leases: Default::default(),
    };
    settings.fast_preview = false;
    settings.max_segment_seconds = Some(6.0);
    let (selected, vad) = engine.offline_for(&settings).expect("same Qwen weights");
    assert!(Arc::ptr_eq(&selected, &primary));
    assert_eq!(vad, std::path::Path::new("verified-vad"));
    settings.hotwords.push("Voiceless".into());
    assert!(engine.offline_for(&settings).is_none());
    settings.model = "sense-voice-int8".into();
    let (selected, _) = engine.offline_for(&settings).expect("resident SenseVoice");
    assert!(Arc::ptr_eq(&selected, &preview));
    settings.num_threads += 1;
    assert!(engine.offline_for(&settings).is_none());
    settings.num_threads -= 1;
    settings.provider = Some("cuda".into());
    assert!(engine.offline_for(&settings).is_none());
}

#[test]
fn gguf_ignores_sherpa_threads_but_respects_device_and_vocabulary() {
    let mut settings = LocalConfig {
        model: "qwen3-asr-0.6b-gguf".into(),
        provider: Some("cpu".into()),
        ..Default::default()
    };
    let engine = WarmEngine::Offline {
        local: settings.clone(),
        recognizer: decoder(),
        preview: None,
        vad_model: "verified-vad".into(),
        leases: Default::default(),
    };
    settings.num_threads += 1;
    assert!(engine.offline_for(&settings).is_some());
    settings.provider = Some("auto".into());
    assert!(engine.offline_for(&settings).is_none());
    settings.provider = Some("cpu".into());
    settings.hotwords.push("Voiceless".into());
    assert!(engine.offline_for(&settings).is_none());
}

#[test]
fn a_resident_gguf_rejects_invalid_words_without_reopening_the_model() {
    use voiceless::config::AppConfig;
    use voiceless::transcription_jobs::{
        FailureCode, Recognition, RecognitionRequest, RuntimeRecognition, Transport,
    };

    let mut config = AppConfig::default();
    config.local.model = "imported-vocabulary-test-gguf".into();
    config.local.provider = Some("cpu".into());
    let primary = decoder();
    let warm = Arc::new(WarmEngine::Offline {
        local: config.local.clone(),
        recognizer: primary.clone(),
        preview: None,
        vad_model: "verified-vad".into(),
        leases: Default::default(),
    });
    let request = RecognitionRequest {
        model: config.local.model.clone(),
        transport: Transport::Local,
        language: None,
        cloud_authorized: false,
    };
    let current = warm.clone();
    let mut scoped = config.clone();
    scoped.text.hotwords.push("bad\0word".into());
    let runtime = RuntimeRecognition::new(move || Some(current.clone()), move || scoped.clone());
    let Err(failure) = runtime.open(&request, 0) else {
        panic!("invalid vocabulary accepted");
    };
    assert_eq!(failure.code, FailureCode::Model);
    assert_eq!(failure.message, "invalid vocabulary");
    let (unchanged, _) = warm.offline_for(&config.local).unwrap();
    assert!(Arc::ptr_eq(&unchanged, &primary));
}

#[test]
fn sensevoice_ignores_bias_words_but_respects_thread_count() {
    let mut settings = LocalConfig {
        model: "sense-voice-int8".into(),
        ..Default::default()
    };
    let engine = WarmEngine::Offline {
        local: settings.clone(),
        recognizer: decoder(),
        preview: None,
        vad_model: "verified-vad".into(),
        leases: Default::default(),
    };
    settings.hotwords.push("Voiceless".into());
    assert!(engine.offline_for(&settings).is_some());
    settings.num_threads += 1;
    assert!(engine.offline_for(&settings).is_none());
}
