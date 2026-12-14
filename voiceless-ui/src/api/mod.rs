//! The daemon's control surface as the desktop window uses it: the loopback
//! console HTTP API for everything the console can do, and D-Bus for the
//! quick actions that have to work without the console.

pub mod client;
pub mod control;
pub mod events;
pub mod models;
pub mod stats;

#[derive(serde::Deserialize)]
pub(crate) struct TextExport {
    pub name: String,
    pub text: String,
}

impl TextExport {
    pub fn into_reader(self) -> (String, std::io::Cursor<Vec<u8>>) {
        (self.name, std::io::Cursor::new(self.text.into_bytes()))
    }
}

#[cfg(test)]
pub(crate) mod fake;
