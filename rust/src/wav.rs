//! Container parsing shared by batch, imported media and recording previews.
//! The caller decides which codecs and streaming size markers it accepts.

use std::io::{self, Read, Seek};

pub(crate) enum Error {
    Io(io::Error),
    NotWave,
    ShortFormat,
    MissingFormat,
    MissingData,
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

pub(crate) struct Header {
    pub tag: u16,
    pub subformat: Option<u16>,
    pub channels: u16,
    pub rate: u32,
    pub bits: u16,
    pub riff_size: u32,
    pub declared: u64,
    pub available: u64,
}

pub(crate) fn is_wave(riff: &[u8; 12]) -> bool {
    &riff[..4] == b"RIFF" && &riff[8..] == b"WAVE"
}

/// Leave the reader at the first data byte. Skip padded chunks without allocating
/// their declared size. Only the first 26 fmt bytes can affect our decoders.
pub(crate) fn read(reader: &mut (impl Read + Seek + ?Sized), len: u64) -> Result<Header, Error> {
    let mut riff = [0; 12];
    if len < 12 {
        return Err(Error::NotWave);
    }
    reader.read_exact(&mut riff)?;
    if !is_wave(&riff) {
        return Err(Error::NotWave);
    }
    let mut remaining = len - 12;
    let mut fields = [0; 26];
    let mut fmt_len = 0;
    while remaining >= 8 {
        let mut chunk = [0; 8];
        reader.read_exact(&mut chunk)?;
        remaining -= 8;
        let size = u64::from(u32::from_le_bytes(chunk[4..].try_into().unwrap()));
        let mut skip = size + (size & 1);
        match &chunk[..4] {
            b"data" => {
                if fmt_len == 0 {
                    return Err(Error::MissingFormat);
                }
                let tag = u16::from_le_bytes([fields[0], fields[1]]);
                return Ok(Header {
                    tag,
                    subformat: (tag == 0xfffe && fmt_len >= 26)
                        .then(|| u16::from_le_bytes([fields[24], fields[25]])),
                    channels: u16::from_le_bytes([fields[2], fields[3]]),
                    rate: u32::from_le_bytes(fields[4..8].try_into().unwrap()),
                    bits: u16::from_le_bytes([fields[14], fields[15]]),
                    riff_size: u32::from_le_bytes(riff[4..8].try_into().unwrap()),
                    declared: size,
                    available: remaining,
                });
            }
            b"fmt " => {
                if size.min(remaining) < 16 {
                    return Err(Error::ShortFormat);
                }
                fmt_len = size.min(remaining).min(fields.len() as u64) as usize;
                reader.read_exact(&mut fields[..fmt_len])?;
                skip -= fmt_len as u64;
            }
            _ => {}
        }
        remaining = remaining.saturating_sub(size + (size & 1));
        if remaining >= 8 && skip > 0 {
            reader.seek_relative(skip as i64)?;
        }
    }
    Err(Error::MissingData)
}
