use std::fs::File;
use std::io::{self, BufReader, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use rodio::{Decoder, DeviceSinkBuilder, MixerDeviceSink, Player, Source, cpal::StreamError};

use super::operation_error;

/// A recording playing on the default audio device. Keep one handle in the
/// window, replacing it on track changes. Dropping it stops playback.
pub struct AudioPlayback {
    player: Player,
    device: MixerDeviceSink,
    device_error: Arc<OnceLock<StreamError>>,
    path: PathBuf,
    offset: Duration,
    duration: Option<Duration>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlaybackStatus {
    pub position: Duration,
    pub duration: Option<Duration>,
    pub paused: bool,
    pub finished: bool,
}

impl AudioPlayback {
    /// Stream from a local or exported audio file without reading it all into
    /// memory. Open the file and device on a background worker.
    pub fn play_file(path: impl Into<PathBuf>) -> io::Result<Self> {
        Self::play_file_at(path, Duration::ZERO)
    }

    /// Start at a review paragraph without first playing the start of the file.
    pub fn play_file_at(path: impl Into<PathBuf>, position: Duration) -> io::Result<Self> {
        let path = path.into();
        let source = decode_file(&path)?;
        Self::start(path, source, position)
    }

    pub fn pause(&self) {
        self.player.pause();
    }

    pub fn resume(&self) -> io::Result<()> {
        self.check_device()?;
        if self.player.empty() {
            return Err(operation_error(
                "Resume audio",
                ErrorKind::InvalidInput,
                "the recording has ended; seek or start it again",
            ));
        }
        self.player.play();
        Ok(())
    }

    /// Seek within the recording while preserving pause state. Seeking opens
    /// and positions a decoder before swapping players; it must not run on
    /// the UI thread, and a failed seek leaves the current player unchanged.
    pub fn seek(&mut self, position: Duration) -> io::Result<()> {
        self.check_device()?;
        let source = decode_file(&self.path)?;
        self.seek_source(source, position)
    }

    /// Sample the playhead and report failures signaled by the output device.
    pub fn status(&self) -> io::Result<PlaybackStatus> {
        self.check_device()?;
        let finished = self.player.empty();
        let position = self.offset.saturating_add(self.player.get_pos());
        Ok(PlaybackStatus {
            position: self.duration.map_or(position, |end| {
                if finished { end } else { position.min(end) }
            }),
            duration: self.duration,
            paused: !finished && self.player.is_paused(),
            finished,
        })
    }

    fn start(
        path: PathBuf,
        mut source: impl Source + Send + 'static,
        position: Duration,
    ) -> io::Result<Self> {
        let (offset, duration) = position_source(&mut source, position)?;
        let device_error = Arc::new(OnceLock::new());
        let reported_error = Arc::clone(&device_error);
        let mut device = DeviceSinkBuilder::from_default_device()
            .and_then(|builder| {
                builder
                    .with_error_callback(move |error| {
                        let _ = reported_error.set(error);
                    })
                    .open_stream()
            })
            .map_err(|error| {
                operation_error("Open audio output device", ErrorKind::NotConnected, error)
            })?;
        device.log_on_drop(false);
        let player = Player::connect_new(device.mixer());
        if duration != Some(offset) {
            player.append(source);
        }
        let playback = Self {
            player,
            device,
            device_error,
            path,
            offset,
            duration,
        };
        playback.check_device()?;
        Ok(playback)
    }

    fn seek_source(
        &mut self,
        mut source: impl Source + Send + 'static,
        position: Duration,
    ) -> io::Result<()> {
        let (position, duration) = position_source(&mut source, position)?;
        self.check_device()?;

        // Player::try_seek waits for the audio callback to service its request.
        // A disconnect or EOF may leave no active source to service the seek.
        let paused = self.player.is_paused() && !self.player.empty();
        let next = Player::connect_new(self.device.mixer());
        if duration != Some(position) {
            next.pause();
            next.append(source);
        }
        self.player = next;
        if !paused {
            self.player.play();
        }
        self.offset = position;
        self.duration = duration;
        Ok(())
    }

    fn check_device(&self) -> io::Result<()> {
        match self.device_error.get() {
            Some(error) => Err(operation_error(
                "Play audio",
                ErrorKind::NotConnected,
                error,
            )),
            None => Ok(()),
        }
    }
}

fn position_source(
    source: &mut impl Source,
    position: Duration,
) -> io::Result<(Duration, Option<Duration>)> {
    let duration = source.total_duration();
    let position = duration.map_or(position, |end| position.min(end));
    if !position.is_zero() && duration != Some(position) {
        source
            .try_seek(position)
            .map_err(|error| operation_error("Seek in audio", ErrorKind::Other, error))?;
    }
    Ok((position, duration))
}

fn decode_file(path: &Path) -> io::Result<Decoder<BufReader<File>>> {
    let file = File::open(path)
        .map_err(|error| operation_error("Open audio file", error.kind(), error))?;
    Decoder::try_from(file)
        .map_err(|error| operation_error("Decode audio file", ErrorKind::InvalidData, error))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Four signed 16-bit mono PCM samples at 8 kHz, in an ordinary WAV file.
    const WAV: &[u8] = b"RIFF\x2c\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data\x08\0\0\0\0\0\0\x40\0\xc0\0\0";

    fn fixture(bytes: &[u8]) -> tempfile::NamedTempFile {
        use std::io::Write as _;
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(bytes).unwrap();
        file
    }

    #[test]
    fn decodes_exported_wav_without_an_output_device() {
        let file = fixture(WAV);
        let decoder = decode_file(file.path()).unwrap();
        assert_eq!(decoder.channels().get(), 1);
        assert_eq!(decoder.sample_rate().get(), 8_000);
        assert_eq!(decoder.total_duration(), Some(Duration::from_micros(500)));
        assert_eq!(decoder.collect::<Vec<_>>(), vec![0.0, 0.5, -0.5, 0.0]);
    }

    #[test]
    fn positions_a_review_track_before_playback() {
        let file = fixture(WAV);
        let mut source = decode_file(file.path()).unwrap();
        let requested = Duration::from_micros(125);
        assert_eq!(
            position_source(&mut source, requested).unwrap(),
            (requested, Some(Duration::from_micros(500)))
        );
        assert_eq!(source.next(), Some(0.5));

        assert_eq!(
            position_source(&mut source, Duration::from_secs(2)).unwrap(),
            (Duration::from_micros(500), Some(Duration::from_micros(500)))
        );
    }

    #[test]
    fn rejects_invalid_audio_before_opening_a_device() {
        let file = fixture(b"not an audio stream");
        match AudioPlayback::play_file(file.path()) {
            Err(error) => assert_eq!(error.kind(), ErrorKind::InvalidData),
            Ok(_) => panic!("invalid audio was accepted"),
        }
    }

    #[test]
    fn reports_the_real_missing_file_error_before_opening_a_device() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("Cargo.toml")
            .join("not-an-audio-file");
        match AudioPlayback::play_file(path) {
            Err(error) => assert!(matches!(
                error.kind(),
                ErrorKind::NotFound | ErrorKind::NotADirectory
            )),
            Ok(_) => panic!("nonexistent audio file was accepted"),
        }
    }
}
