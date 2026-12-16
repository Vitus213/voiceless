use std::path::PathBuf;
use std::sync::LazyLock;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Language {
    #[default]
    Chinese,
    English,
}

impl Language {
    pub fn text(self, chinese: &'static str, english: &'static str) -> &'static str {
        match self {
            Self::Chinese => chinese,
            Self::English => english,
        }
    }

    pub fn t(self, text: &str) -> &str {
        static STRINGS: LazyLock<serde_json::Value> = LazyLock::new(|| {
            serde_json::from_str(include_str!("../../../frontend/src/strings.en.json"))
                .expect("the console language dictionary is valid JSON")
        });
        match self {
            Self::Chinese => text,
            Self::English => STRINGS["strings"][text].as_str().unwrap_or(text),
        }
    }
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
pub struct DisplayPreferences {
    pub language: Language,
    pub reduced_motion: bool,
    /// Stable scheme identifier shared with the appearance menu.
    pub scheme: String,
    /// Select light colors independently of the scheme.
    pub light: bool,
}

impl DisplayPreferences {
    fn path() -> Option<PathBuf> {
        Some(
            dirs::config_dir()?
                .join("voiceless-ui")
                .join("display.json"),
        )
    }

    pub fn load() -> Self {
        Self::path()
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|raw| serde_json::from_slice(&raw).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let path =
            Self::path().ok_or_else(|| std::io::Error::other("config directory unavailable"))?;
        std::fs::create_dir_all(path.parent().unwrap())?;
        let temp = path.with_extension(format!(
            "{}.{}.tmp",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        let data = serde_json::to_vec(self)?;
        if let Err(error) = std::fs::write(&temp, data).and_then(|()| std::fs::rename(&temp, path))
        {
            let _ = std::fs::remove_file(temp);
            return Err(error);
        }
        Ok(())
    }
}
