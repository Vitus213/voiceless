//! Contract tests for the batch path (`batch.rs`) without a network or a
//! model: the WAV parser (`load_wav_pcm16`) on hand-written minimal RIFF
//! files, and `CloudBatchClient` driven through `ScriptedBatchPoster`, a
//! `BatchPoster` fake that records every call (URL, bearer) and pops
//! scripted `(status, body)` responses. The local SenseVoice backend has
//! no test here (it needs a model).

mod common;

use std::io::Write;
use std::process::Command;
use std::time::Duration;

use parking_lot::Mutex;
use std::sync::Arc;
use tempfile::tempdir;
use voiceless::batch::{load_wav_pcm16, BatchError, BatchPoster, CloudBatchClient};

/// Write a minimal 44-byte-header WAV: RIFF/WAVE, a 16-byte PCM `fmt `
/// chunk (mono, 16 kHz, 16 bit) and a `data` chunk with `samples`.
fn write_wav(path: &std::path::Path, samples: &[i16]) {
    let mut file = std::fs::File::create(path).expect("create wav");
    let data_bytes: Vec<u8> = samples
        .iter()
        .flat_map(|sample| sample.to_le_bytes())
        .collect();
    let data_len = data_bytes.len() as u32;
    let riff_len = 36 + data_len;
    file.write_all(b"RIFF").unwrap();
    file.write_all(&riff_len.to_le_bytes()).unwrap();
    file.write_all(b"WAVE").unwrap();
    file.write_all(b"fmt ").unwrap();
    file.write_all(&16u32.to_le_bytes()).unwrap();
    file.write_all(&1u16.to_le_bytes()).unwrap(); // PCM
    file.write_all(&1u16.to_le_bytes()).unwrap(); // mono
    file.write_all(&16000u32.to_le_bytes()).unwrap();
    file.write_all(&32000u32.to_le_bytes()).unwrap(); // byte rate
    file.write_all(&2u16.to_le_bytes()).unwrap(); // block align
    file.write_all(&16u16.to_le_bytes()).unwrap(); // bits
    file.write_all(b"data").unwrap();
    file.write_all(&data_len.to_le_bytes()).unwrap();
    file.write_all(&data_bytes).unwrap();
}

#[test]
fn unsupported_batch_override_fails_before_recording_or_wav_io() {
    let root = tempdir().expect("temporary root");
    let missing_wav = root.path().join("missing.wav");
    for args in [
        vec!["transcribe", missing_wav.to_str().unwrap()],
        vec!["record", "--seconds", "0.1", "--no-inject"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_voiceless"))
            .args(args)
            .args(["--backend", "hybrid"])
            .env("XDG_CONFIG_HOME", root.path())
            .env("PATH", root.path())
            .output()
            .expect("run batch command");
        let error = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1));
        assert!(
            error.contains("hybrid") && error.contains("cloud or local"),
            "{error}"
        );
    }
}

#[test]
fn explicit_batch_config_is_validated_before_opening_audio() {
    let root = tempdir().unwrap();
    let path = root.path().join("selected.toml");
    std::fs::write(&path, "[asr]\nbatch_backend = 'invalid-selected-backend'\n").unwrap();
    for command in [["transcribe", "missing.wav"], ["record", "--no-inject"]] {
        let output = Command::new(env!("CARGO_BIN_EXE_voiceless"))
            .arg("--config")
            .arg(&path)
            .args(command)
            .env("XDG_CONFIG_HOME", root.path())
            .env("PATH", root.path())
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1));
        assert!(
            error.contains("asr.batch_backend") && error.contains("invalid-selected-backend"),
            "{error}"
        );
    }
}

#[test]
fn wav_loader_accepts_mono_pcm16_16khz() {
    let root = tempdir().expect("temporary root");
    let path = root.path().join("sample.wav");
    write_wav(&path, &[1, -2, 3, -4]);

    let pcm = load_wav_pcm16(&path).expect("load wav");
    assert_eq!(pcm.len(), 8);
    assert_eq!(&pcm[0..2], &1i16.to_le_bytes());
    assert_eq!(&pcm[2..4], &(-2i16).to_le_bytes());
}

#[cfg(target_os = "linux")]
#[test]
fn wav_loader_skips_large_padded_metadata_without_reading_it() {
    use std::io::{Seek, SeekFrom};

    fn read_bytes() -> u64 {
        std::fs::read_to_string("/proc/thread-self/io")
            .unwrap()
            .lines()
            .find_map(|line| line.strip_prefix("rchar: "))
            .unwrap()
            .parse()
            .unwrap()
    }

    let root = tempdir().unwrap();
    let path = root.path().join("metadata.wav");
    let mut file = std::fs::File::create(&path).unwrap();
    let size = 8 * 1024 * 1024 - 1_u32;
    let mut header = voiceless::capture::wav_header(4, 16000);
    header[4..8].copy_from_slice(&(40 + 8 + size + 1).to_le_bytes());
    file.write_all(&header[..36]).unwrap();
    file.write_all(b"LIST").unwrap();
    file.write_all(&size.to_le_bytes()).unwrap();
    file.seek(SeekFrom::Current(i64::from(size) + 1)).unwrap();
    file.write_all(&header[36..]).unwrap();
    file.write_all(&[1, 2, 3, 4]).unwrap();
    drop(file);

    // Count only this test thread's reads, independent of the page cache or parallel tests.
    let before = read_bytes();
    assert_eq!(load_wav_pcm16(&path).unwrap(), [1, 2, 3, 4]);
    let read = read_bytes() - before;
    assert!(read < 1024 * 1024, "read {read} bytes for four PCM bytes");
}

#[test]
fn batch_uses_only_declared_whole_samples_and_keeps_format_errors() {
    let root = tempdir().unwrap();
    let path = root.path().join("clip.wav");
    assert!(matches!(load_wav_pcm16(&path), Err(BatchError::Io(_))));
    let mut wav = voiceless::capture::wav_header(5, 16000).to_vec();
    wav.extend_from_slice(&[1, 2, 3, 4, 5]);
    for (length, expected) in [(0, 0), (3, 2), (5, 4), (500, 4), (u32::MAX, 4)] {
        wav[40..44].copy_from_slice(&length.to_le_bytes());
        std::fs::write(&path, &wav).unwrap();
        assert_eq!(load_wav_pcm16(&path).unwrap(), &wav[44..44 + expected]);
    }
    let invalid = |bytes: &[u8], expected: &str| {
        std::fs::write(&path, bytes).unwrap();
        let Err(BatchError::Wav(reason)) = load_wav_pcm16(&path) else {
            panic!("expected a WAV error for {expected}");
        };
        assert_eq!(reason, expected);
    };
    invalid(
        &wav[..11],
        &format!("not a RIFF/WAVE file: {}", path.display()),
    );
    invalid(&wav[..30], "fmt chunk too short");
    invalid(&wav[..36], "no data chunk found");
    invalid(
        &[&wav[..12], &wav[36..]].concat(),
        "data chunk before fmt chunk",
    );
    wav[34] = 8;
    invalid(&wav, "wav must be PCM16");
    wav[20..22].copy_from_slice(&0xfffe_u16.to_le_bytes());
    invalid(&wav, "wav must be uncompressed PCM");
}

/// Stereo and 8 kHz files are rejected with messages naming the rule; a
/// `data` size of 0xFFFFFFFF is clamped to the bytes actually present.
#[test]
fn wav_loader_rejects_wrong_format_and_clamps_oversized_data_length() {
    let root = tempdir().expect("temporary root");

    // Stereo rejected.
    let path = root.path().join("stereo.wav");
    write_wav(&path, &[1, 2]);
    std::fs::write(
        &path,
        patch_wav_fields(&std::fs::read(&path).unwrap(), Some(2), None, None),
    )
    .unwrap();
    assert!(matches!(load_wav_pcm16(&path), Err(BatchError::Wav(msg)) if msg.contains("mono")));

    // Wrong rate rejected.
    let path = root.path().join("rate.wav");
    write_wav(&path, &[1, 2]);
    std::fs::write(
        &path,
        patch_wav_fields(&std::fs::read(&path).unwrap(), None, Some(8000), None),
    )
    .unwrap();
    assert!(matches!(load_wav_pcm16(&path), Err(BatchError::Wav(msg)) if msg.contains("16000")));

    // RF64-style huge data length must clamp to the actual bytes.
    let path = root.path().join("clamp.wav");
    write_wav(&path, &[1, 2]);
    std::fs::write(
        &path,
        patch_wav_fields(&std::fs::read(&path).unwrap(), None, None, Some(0xFFFFFFFF)),
    )
    .unwrap();
    let pcm = load_wav_pcm16(&path).expect("clamped load");
    assert_eq!(pcm.len(), 4);
}

/// Overwrite header fields in place of a `write_wav` file: channels at
/// bytes 22..24, sample rate at 24..28, `data` size at 40..44.
fn patch_wav_fields(
    bytes: &[u8],
    channels: Option<u16>,
    rate: Option<u32>,
    data_len: Option<u32>,
) -> Vec<u8> {
    let mut out = bytes.to_vec();
    if let Some(channels) = channels {
        out[22..24].copy_from_slice(&channels.to_le_bytes());
    }
    if let Some(rate) = rate {
        out[24..28].copy_from_slice(&rate.to_le_bytes());
    }
    if let Some(len) = data_len {
        // data chunk header starts at offset 36 for this minimal layout.
        out[40..44].copy_from_slice(&len.to_le_bytes());
    }
    out
}

/// `BatchPoster` fake: `responses` is a stack (popped from the end, so
/// script them in reverse order; exhausted = HTTP 500), `calls` records
/// the URL, bearer and JSON for each request.
struct ScriptedBatchPoster {
    responses: Arc<Mutex<Vec<(u16, String)>>>,
    calls: Arc<Mutex<Vec<Post>>>,
}

struct Post {
    url: String,
    bearer: String,
    body: String,
}

impl BatchPoster for ScriptedBatchPoster {
    fn post_json(
        &self,
        url: &str,
        body: &str,
        bearer: &str,
        _timeout: Duration,
    ) -> Result<(u16, String), BatchError> {
        self.calls.lock().push(Post {
            url: url.into(),
            bearer: bearer.into(),
            body: body.into(),
        });
        let response = self
            .responses
            .lock()
            .pop()
            .unwrap_or_else(|| (500, String::new()));
        Ok(response)
    }
}

fn client_with(poster: ScriptedBatchPoster) -> CloudBatchClient<ScriptedBatchPoster> {
    CloudBatchClient::new(
        "https://dashscope.example.com/".to_owned(),
        "sk-test".to_owned(),
        "qwen3-asr-flash-2026-02-10".to_owned(),
        Duration::from_secs(1),
        poster,
    )
}

/// A 200 with one content item: the trimmed text is returned, the request
/// went to `<base_url>/api/v1/services/aigc/multimodal-generation/generation`
/// (trailing slash of the base URL removed) with the configured key.
#[test]
fn cloud_client_sends_base64_wav_and_returns_first_text() {
    let poster = ScriptedBatchPoster {
        responses: Arc::new(Mutex::new(vec![(
            200,
            serde_json::json!({
                "output": {"choices": [{"message": {"content": [{"text": "  你好世界  "}]}}]}
            })
            .to_string(),
        )])),
        calls: Arc::new(Mutex::new(Vec::new())),
    };
    let calls = poster.calls.clone();
    let client = client_with(poster);

    let text = client
        .transcribe_wav_bytes(b"RIFFfake")
        .expect("transcribe");
    assert_eq!(text, "你好世界");
    let Post { url, bearer, body } = &calls.lock()[0];
    let request: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(
        request["input"]["messages"][0]["content"][0]["audio"],
        "data:audio/wav;base64,UklGRmZha2U="
    );
    assert_eq!(
        url,
        "https://dashscope.example.com/api/v1/services/aigc/multimodal-generation/generation"
    );
    assert_eq!(bearer, "sk-test");
}

#[test]
fn cloud_client_treats_401_403_as_auth_failures_without_retry() {
    let poster = ScriptedBatchPoster {
        responses: Arc::new(Mutex::new(vec![(403, String::new())])),
        calls: Arc::new(Mutex::new(Vec::new())),
    };
    let calls = poster.calls.clone();
    let client = client_with(poster);

    let error = client.transcribe_wav_bytes(b"x").expect_err("auth failure");
    assert!(matches!(error, BatchError::CloudAuth(403)), "{error:?}");
    assert_eq!(calls.lock().len(), 1, "auth failures must not retry");
}

/// A 503 followed by a 200: two calls, the second one's text is returned.
#[test]
fn cloud_client_retries_transient_errors_then_succeeds() {
    let poster = ScriptedBatchPoster {
        responses: Arc::new(Mutex::new(vec![
            (
                200,
                serde_json::json!({
                    "output": {"choices": [{"message": {"content": [{"text": "重试成功"}]}}]}
                })
                .to_string(),
            ),
            (503, String::new()),
        ])),
        calls: Arc::new(Mutex::new(Vec::new())),
    };
    let calls = poster.calls.clone();
    let mut client = client_with(poster);
    client.model = "test\"模型\n\\".into();
    let text = client.transcribe_wav_bytes(b"x").expect("eventual success");
    assert_eq!(text, "重试成功");
    let calls = calls.lock();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].body, calls[1].body);
    let request: serde_json::Value = serde_json::from_str(&calls[0].body).unwrap();
    assert_eq!(request["model"], client.model);
    assert_eq!(request["input"]["messages"][0]["role"], "user");
    assert_eq!(
        request["input"]["messages"][0]["content"][0]["audio"],
        "data:audio/wav;base64,eA=="
    );
}

#[test]
fn cloud_client_requires_api_key() {
    let poster = ScriptedBatchPoster {
        responses: Arc::new(Mutex::new(Vec::new())),
        calls: Arc::new(Mutex::new(Vec::new())),
    };
    let calls = poster.calls.clone();
    let mut client = client_with(poster);
    client.api_key = String::new();

    let error = client.transcribe_wav_bytes(b"x").expect_err("missing key");
    assert!(matches!(error, BatchError::CloudAuth(0)), "{error:?}");
    assert!(calls.lock().is_empty(), "no network call without a key");
}

/// `content: []` (silence) is `Ok("")`, not an error.
#[test]
fn empty_content_array_maps_to_empty_text() {
    let poster = ScriptedBatchPoster {
        responses: Arc::new(Mutex::new(vec![(
            200,
            serde_json::json!({
                "output": {"choices": [{"message": {"content": []}}]}
            })
            .to_string(),
        )])),
        calls: Arc::new(Mutex::new(Vec::new())),
    };
    let client = client_with(poster);
    assert_eq!(client.transcribe_wav_bytes(b"x").expect("silent"), "");
}

/// Keep a partial chunk across the timer and append PCM flushed on SIGINT.
#[cfg(target_os = "linux")]
#[test]
fn timed_recorder_preserves_samples_and_reports_early_exit() {
    use std::os::unix::fs::PermissionsExt;
    if let Some(destination) = std::env::var_os("VOICELESS_TEST_CAPTURE_WAV") {
        let result = voiceless::batch::record_seconds(0.3, destination.as_ref(), None);
        if std::env::var_os("VOICELESS_TEST_RECORDER_EXIT").is_some() {
            assert!(result.unwrap_err().to_string().contains("recorder"));
        } else {
            result.unwrap();
        }
        return;
    }
    let dir = tempdir().unwrap();
    // The stand-in answers `--help` as `pw-record` does on Ubuntu 24.04,
    // which is how the recorder tells it can be talked to. The graph is
    // never read for the system default's stream; a read would fail loudly.
    for (name, script) in [
        (
            "pw-record",
            "#!/bin/sh\ncase \"$1\" in --help) echo '  -P  --properties   Set node properties'; exit 0;; esac\n\
             [ -z \"$VOICELESS_TEST_RECORDER_EXIT\" ] || exit 3\ntrap 'printf BC; exit 0' INT\n\
             printf '\\001\\002'\nwhile :; do sleep 0.01; done",
        ),
        ("pw-dump", "#!/bin/sh\necho 'no graph in this test' >&2\nexit 1\n"),
    ] {
        let path = dir.path().join(name);
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let destination = dir.path().join("take.wav");
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "--exact",
            "timed_recorder_preserves_samples_and_reports_early_exit",
        ])
        .env("VOICELESS_TEST_CAPTURE_WAV", &destination)
        .env("XDG_RUNTIME_DIR", dir.path())
        .env("XDG_DATA_HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path())
        .env(
            "PATH",
            std::env::join_paths(
                std::iter::once(dir.path().to_owned())
                    .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
            )
            .unwrap(),
        );
    assert!(command.status().unwrap().success());
    assert_eq!(load_wav_pcm16(&destination).unwrap(), [1, 2, b'B', b'C']);
    assert!(command
        .env("VOICELESS_TEST_RECORDER_EXIT", "1")
        .status()
        .unwrap()
        .success());
}
