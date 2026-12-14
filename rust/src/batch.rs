//! Batch transcription: WAV parsing plus cloud (DashScope multimodal
//! generation) and local (Sherpa offline SenseVoice) backends, selected by
//! `[asr] batch_backend = "cloud" | "local"` (`"sensevoice"` is accepted
//! as an alias of `local`). Used by `batch_cmd.rs` (`voiceless transcribe`,
//! `voiceless record`); `load_wav_pcm16` is also the WAV reader of
//! `benchmark_cmd.rs`, `latency_cmd.rs` and the audio-retention test.
//!
//! This is the non-realtime path: no coordinator, no `RealtimeEvent`s, no
//! ready gate and no partial text. One blocking HTTP request (cloud) or one
//! offline decode (local) returns the whole transcript, or an error. The
//! cloud backend reads `[cloud] base_url`, `api_key`, `model` and
//! `timeout_seconds` (the HTTP model, not `realtime_model`); the local
//! backend reads only `[asr] batch_model_dir`, a directory holding
//! `model.int8.onnx` and `tokens.txt`. There is no managed-catalog
//! resolution on this path: without `batch_model_dir` the local backend
//! fails with a "requires a model directory" error.
//!
//! Failure semantics: every error is a `BatchError`; the cloud client
//! retries transient HTTP failures up to three attempts and nothing here
//! ever switches backend. Everything blocks (ureq, Sherpa, the `pw-record`
//! child), so `batch_cmd.rs` runs it on `spawn_blocking`.

use std::fs::File;
use std::io::{self, BufReader, Read, Seek};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::capture::{pcm_samples, SAMPLE_RATE};

/// Any batch-path failure, rendered as the `Voiceless: ...` stderr line.
#[derive(Debug, thiserror::Error)]
pub enum BatchError {
    /// The input is not a 16 kHz mono PCM16 RIFF/WAVE file.
    #[error("wav file invalid: {0}")]
    Wav(String),
    /// HTTP transport, non-2xx status or an unparsable DashScope response.
    #[error("cloud transcription failed: {0}")]
    Cloud(String),
    /// HTTP 401/403 from DashScope, or `0` when `[cloud] api_key` is empty
    /// (no request is made in that case).
    #[error("cloud authentication failed: HTTP {0}")]
    CloudAuth(u16),
    /// Local model problems, unknown backend names and `pw-record` exits.
    #[error("local transcription failed: {0}")]
    Local(String),
    /// Reading the WAV or spawning `pw-record` failed.
    #[error("io: {0}")]
    Io(#[from] io::Error),
}

/// A finished batch transcription: the trimmed text (possibly empty for
/// silence) and the backend name as the caller selected it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchResult {
    pub text: String,
    pub backend: String,
}

/// Load complete little-endian samples from the first data chunk. Ignore
/// trailing chunks and clamp overstated lengths to the actual file size.
pub fn load_wav_pcm16(path: &Path) -> Result<Vec<u8>, BatchError> {
    with_wav(path, |reader, _, bytes| {
        let mut pcm = vec![0; bytes];
        reader.read_exact(&mut pcm)?;
        Ok(pcm)
    })
}

trait ReadSeek: Read + Seek {}
impl<R: Read + Seek> ReadSeek for R {}

/// Validate before model selection or authentication. Keep the original handle
/// so the cloud path cannot reopen a different file after validation.
fn with_wav<T>(
    path: &Path,
    consume: impl FnOnce(&mut dyn ReadSeek, u64, usize) -> Result<T, BatchError>,
) -> Result<T, BatchError> {
    use crate::wav::Error;
    let mut file = File::open(path)?;
    let meta = file.metadata()?;
    let (mut regular, mut stream);
    let (reader, len): (&mut dyn ReadSeek, u64) = if meta.is_file() && meta.len() > 0 {
        regular = BufReader::new(file);
        (&mut regular, meta.len())
    } else {
        // Pipes and virtual files have no reliable length or seek position.
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        let len = bytes.len() as u64;
        stream = io::Cursor::new(bytes);
        (&mut stream, len)
    };
    let h = crate::wav::read(reader, len).map_err(|error| match error {
        Error::Io(e) => BatchError::Io(e),
        Error::NotWave => BatchError::Wav(format!("not a RIFF/WAVE file: {}", path.display())),
        Error::ShortFormat => BatchError::Wav("fmt chunk too short".into()),
        Error::MissingFormat => BatchError::Wav("data chunk before fmt chunk".into()),
        Error::MissingData => BatchError::Wav("no data chunk found".into()),
    })?;
    let reason = match (h.tag, h.channels, h.rate, h.bits) {
        (1, 1, SAMPLE_RATE, 16) => {
            return consume(reader, len, (h.declared.min(h.available) & !1) as usize)
        }
        (1, 1, SAMPLE_RATE, _) => "wav must be PCM16".into(),
        (1, 1, rate, _) => format!("wav sample rate must be {SAMPLE_RATE} Hz, got {rate}"),
        (1, ..) => "wav must be mono".into(),
        _ => "wav must be uncompressed PCM".into(),
    };
    Err(BatchError::Wav(reason))
}

/// HTTP boundary for the batch endpoint; injectable for fixture tests.
pub trait BatchPoster {
    /// POST `body` (JSON) to `url` with `Authorization: Bearer <bearer>`
    /// and the given overall timeout. Returns the HTTP status and body for
    /// any status (the client decides what a status means); `Err` only for
    /// transport failures. Blocking.
    fn post_json(
        &self,
        url: &str,
        body: &str,
        bearer: &str,
        timeout: Duration,
    ) -> Result<(u16, String), BatchError>;
}

/// Production `BatchPoster` over ureq (blocking, one connection per call).
pub struct UreqBatchPoster;

impl BatchPoster for UreqBatchPoster {
    fn post_json(
        &self,
        url: &str,
        body: &str,
        bearer: &str,
        timeout: Duration,
    ) -> Result<(u16, String), BatchError> {
        use ureq::OrAnyStatus;
        let response = ureq::post(url)
            .timeout(timeout)
            .set("Content-Type", "application/json")
            .set("Authorization", &format!("Bearer {bearer}"))
            .send_bytes(body.as_bytes())
            .or_any_status()
            .map_err(|error| BatchError::Cloud(error.to_string()))?;
        let status = response.status();
        let body = match response.into_string() {
            Ok(body) => body,
            Err(_) if status >= 400 => String::new(),
            Err(error) => return Err(BatchError::Cloud(error.to_string())),
        };
        Ok((status, body))
    }
}

/// DashScope multimodal generation endpoint, appended to `[cloud] base_url`.
const GENERATION_PATH: &str = "/api/v1/services/aigc/multimodal-generation/generation";

/// DashScope batch client: one multimodal-generation request per WAV.
/// Generic over the poster so tests script responses without a network.
pub struct CloudBatchClient<P: BatchPoster> {
    /// `[cloud] base_url`; a trailing `/` is tolerated.
    pub base_url: String,
    /// `[cloud] api_key`, sent as a bearer token; empty means no request.
    pub api_key: String,
    /// `[cloud] model` (the HTTP model, e.g. `qwen3-asr-flash-2026-02-10`).
    pub model: String,
    /// Per-attempt HTTP timeout (`[cloud] timeout_seconds`).
    pub timeout: Duration,
    poster: P,
}

impl<P: BatchPoster> CloudBatchClient<P> {
    pub fn new(
        base_url: String,
        api_key: String,
        model: String,
        timeout: Duration,
        poster: P,
    ) -> Self {
        Self {
            base_url,
            api_key,
            model,
            timeout,
            poster,
        }
    }

    /// Encode a complete WAV, including metadata, as a DashScope audio URL.
    pub fn transcribe_wav_bytes(&self, wav_bytes: &[u8]) -> Result<String, BatchError> {
        self.transcribe_reader(wav_bytes, wav_bytes.len() as u64)
    }

    fn transcribe_reader(&self, mut wav: impl Read, len: u64) -> Result<String, BatchError> {
        if self.api_key.trim().is_empty() {
            return Err(BatchError::CloudAuth(0));
        }
        // Only the model needs JSON escaping. Base64 is safe inside a JSON string.
        // Build one request directly, so retries never reread or re-encode audio.
        let model = serde_json::to_string(&self.model).expect("serialize model name");
        let mut body = format!(
            r#"{{"model":{model},"input":{{"messages":[{{"role":"user","content":[{{"audio":"data:audio/wav;base64,"#
        );
        const END: &str = r#""}]}]}}"#;
        let encoded = usize::try_from(len)
            .ok()
            .and_then(|n| base64::encoded_len(n, true))
            .and_then(|n| n.checked_add(END.len()))
            .ok_or_else(|| io::Error::other("WAV too large to encode"))?;
        body.try_reserve_exact(encoded).map_err(io::Error::other)?;
        let mut encoder = base64::write::EncoderStringWriter::from_consumer(
            body,
            &base64::engine::general_purpose::STANDARD,
        );
        if io::copy(&mut wav, &mut encoder)? != len {
            return Err(
                io::Error::new(io::ErrorKind::UnexpectedEof, "WAV changed during upload").into(),
            );
        }
        let mut body = encoder.into_inner();
        body.push_str(END);
        let url = format!("{}{}", self.base_url.trim_end_matches('/'), GENERATION_PATH);
        let mut attempt = 1;
        loop {
            let error = match self
                .poster
                .post_json(&url, &body, &self.api_key, self.timeout)
            {
                Ok((200, body)) => return extract_text(&body),
                Ok((status @ (401 | 403), _)) => return Err(BatchError::CloudAuth(status)),
                Ok((status @ (429 | 500..), _)) => {
                    BatchError::Cloud(format!("HTTP {status} (attempt {attempt})"))
                }
                Ok((status, _)) => return Err(BatchError::Cloud(format!("HTTP {status}"))),
                Err(error) => error,
            };
            if attempt == 3 {
                return Err(error);
            }
            std::thread::sleep(Duration::from_millis(250 * attempt));
            attempt += 1;
        }
    }
}

/// Pull the transcript out of a DashScope response:
/// `output.choices[0].message.content[0].text`, trimmed. An empty
/// `content` array means silence and yields `""`; a missing array or an
/// empty first text is a `Cloud` error (the service answered with
/// something that is not a transcript).
fn extract_text(body: &str) -> Result<String, BatchError> {
    let parsed: serde_json::Value =
        serde_json::from_str(body).map_err(|error| BatchError::Cloud(error.to_string()))?;
    let content = &parsed["output"]["choices"][0]["message"]["content"];
    let Some(items) = content.as_array() else {
        return Err(BatchError::Cloud(
            "response has no content array".to_owned(),
        ));
    };
    if items.is_empty() {
        return Ok(String::new());
    }
    items[0]["text"]
        .as_str()
        .map(str::trim)
        .map(ToOwned::to_owned)
        .filter(|text| !text.is_empty())
        .ok_or_else(|| BatchError::Cloud("response text is empty".to_owned()))
}

/// One-thread SenseVoice, decoding the whole file without VAD.
pub struct LocalBatchRecognizer {
    recognizer: crate::offline_asr::SherpaDecoder,
}

impl LocalBatchRecognizer {
    pub fn new(model_dir: &Path) -> Result<Self, BatchError> {
        use crate::offline_asr::OfflineAsrError;
        let recognizer = crate::offline_asr::sense_voice(model_dir, 1, None).map_err(|error| {
            BatchError::Local(match error {
                OfflineAsrError::ModelDirectoryMissing(dir) => {
                    format!(
                        "local model file missing: {}",
                        dir.join("model.int8.onnx").display()
                    )
                }
                OfflineAsrError::MissingModelFile(path) => {
                    format!("local model file missing: {}", path.display())
                }
                OfflineAsrError::InvalidModelPath(_) => "model path is not valid UTF-8".to_owned(),
                _ => format!(
                    "cannot create offline recognizer from {}",
                    model_dir.display()
                ),
            })
        })?;
        Ok(Self { recognizer })
    }

    /// Decode PCM16 LE 16 kHz mono bytes (from `load_wav_pcm16`) in one
    /// pass and return the trimmed text, `""` for silence. Blocking; never
    /// fails (the `Result` keeps the signature uniform with the cloud path).
    pub fn transcribe_pcm16(&self, pcm: &[u8]) -> Result<String, BatchError> {
        Ok(self.decode(&pcm_samples(pcm).collect::<Vec<_>>()))
    }

    fn decode(&self, samples: &[f32]) -> String {
        crate::offline_asr::Decoder::decode(&self.recognizer, samples, "")
    }
}

#[derive(Clone, Copy)]
pub(crate) enum BatchBackend {
    Cloud,
    Local,
    SenseVoice,
}

impl BatchBackend {
    pub(crate) fn parse(name: &str) -> Result<Self, String> {
        match name {
            "cloud" => Ok(Self::Cloud),
            "local" => Ok(Self::Local),
            "sensevoice" => Ok(Self::SenseVoice),
            _ => Err(format!(
                "unknown batch backend {name:?}; expected cloud or local (also accepts sensevoice). See ASR migration in the README."
            )),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Cloud => "cloud",
            Self::Local => "local",
            Self::SenseVoice => "sensevoice",
        }
    }

    pub(crate) fn transcribe(
        self,
        wav_path: &Path,
        config: &crate::config::AppConfig,
        model_dir: Option<&Path>,
    ) -> Result<BatchResult, BatchError> {
        let text = with_wav(wav_path, |reader, len, bytes| match self {
            Self::Cloud => {
                reader.rewind()?;
                CloudBatchClient::new(
                    config.cloud.base_url.clone(),
                    config.cloud.api_key.clone(),
                    config.cloud.model.clone(),
                    Duration::from_secs_f64(config.cloud.timeout_seconds),
                    UreqBatchPoster,
                )
                .transcribe_reader(reader.take(len), len)
            }
            Self::Local | Self::SenseVoice => {
                let dir = model_dir.ok_or_else(|| {
                    BatchError::Local(
                        "local batch transcription requires a model directory".to_owned(),
                    )
                })?;
                let model = LocalBatchRecognizer::new(dir)?;
                let mut samples = Vec::with_capacity(bytes / 2);
                let mut block = [0; 16 * 1024];
                let mut remaining = bytes;
                while remaining != 0 {
                    let n = remaining.min(block.len());
                    reader.read_exact(&mut block[..n])?;
                    samples.extend(pcm_samples(&block[..n]));
                    remaining -= n;
                }
                Ok(model.decode(&samples))
            }
        })?;
        Ok(BatchResult {
            text,
            backend: self.name().to_owned(),
        })
    }
}

/// Transcribe one PCM16 WAV with `cloud`, `local` or the alias `sensevoice`.
/// The local backend needs a `model_dir`. This call blocks while it loads
/// and runs the model or calls the cloud batch endpoint.
pub fn transcribe(
    wav_path: &Path,
    backend: &str,
    config: &crate::config::AppConfig,
    model_dir: Option<&Path>,
) -> Result<BatchResult, BatchError> {
    BatchBackend::parse(backend)
        .map_err(BatchError::Local)?
        .transcribe(wav_path, config, model_dir)
}

/// Record the selected microphone (or the system default) to a mono PCM16 WAV.
pub fn record_seconds(
    seconds: f64,
    destination: &Path,
    source: Option<&str>,
) -> Result<(), BatchError> {
    use crate::capture::{wav_header, RawCapture};
    use std::io::{Seek as _, Write as _};

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        #[cfg(not(target_os = "linux"))]
        let target = match source {
            Some(source) => Some(
                crate::desktop::audio::require_source(source)
                    .await
                    .map_err(BatchError::Local)?,
            ),
            None => None,
        };
        let mut output = tempfile::NamedTempFile::new_in(
            destination.parent().unwrap_or_else(|| Path::new(".")),
        )?;
        output.write_all(&wav_header(0, SAMPLE_RATE))?;
        #[cfg(target_os = "linux")]
        let mut capture = RawCapture::start(source).await?;
        #[cfg(not(target_os = "linux"))]
        let mut capture = RawCapture::start(target)?;
        let end = tokio::time::sleep(Duration::from_secs_f64(seconds.max(0.0)));
        tokio::pin!(end);
        let mut bytes = 0_u64;
        loop {
            tokio::select! {
                _ = &mut end => break,
                chunk = capture.next_chunk() => {
                    let Some(chunk) = chunk? else { break };
                    output.write_all(&chunk)?;
                    bytes += chunk.len() as u64;
                }
            }
        }
        if let Some(tail) = capture.stop().await? {
            output.write_all(&tail)?;
            bytes += tail.len() as u64;
        }
        output.rewind()?;
        output.write_all(&wav_header(bytes, SAMPLE_RATE))?;
        output.persist(destination).map_err(|error| error.error)?;
        Ok(())
    })
}

/// Scratch WAV for `voiceless record`: `$TMPDIR/voiceless-record-<pid>.wav`
/// (unique per process, removed by `batch_cmd::record` afterwards).
pub fn temp_wav_path() -> PathBuf {
    std::env::temp_dir().join(format!("voiceless-record-{}.wav", std::process::id()))
}
