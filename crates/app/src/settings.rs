//! Choices made in Settings, saved as `settings.toml` next to `theme.toml`
//! in the config folder.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::theme::{self, Variant};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct Settings {
    /// Discord's look or Material's. Picks the built-in theme; a
    /// `theme.toml` in the config folder still wins.
    pub style: Variant,
}

impl Settings {
    /// Reads the saved settings. Missing settings are the defaults; a file
    /// that can't be read comes back as the defaults plus a warning.
    pub fn load() -> (Self, Option<String>) {
        match path() {
            Some(path) => load_from(&path),
            None => (Self::default(), None),
        }
    }

    pub fn save(&self) -> Result<(), String> {
        let path = path().ok_or("there's no config folder on this system")?;
        save_to(self, &path)
    }
}

fn path() -> Option<PathBuf> {
    theme::user_theme_path().map(|theme| theme.with_file_name("settings.toml"))
}

fn load_from(path: &Path) -> (Settings, Option<String>) {
    let raw = match std::fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return (Settings::default(), None)
        }
        Err(err) => {
            return (
                Settings::default(),
                Some(format!("couldn't read {}: {err}", path.display())),
            )
        }
    };
    match toml::from_str(&raw) {
        Ok(settings) => (settings, None),
        Err(err) => (
            Settings::default(),
            Some(format!(
                "{} isn't valid, using the defaults: {err}",
                path.display()
            )),
        ),
    }
}

fn save_to(settings: &Settings, path: &Path) -> Result<(), String> {
    let raw = toml::to_string(settings).map_err(|e| e.to_string())?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("couldn't create {}: {e}", dir.display()))?;
    }
    std::fs::write(path, raw).map_err(|e| format!("couldn't save {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("wisp-settings-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("settings.toml")
    }

    #[test]
    fn saves_and_loads_the_style() {
        let path = temp("roundtrip");
        let settings = Settings {
            style: Variant::Discord,
        };
        save_to(&settings, &path).unwrap();
        assert!(std::fs::read_to_string(&path).unwrap().contains("discord"));
        assert_eq!(load_from(&path), (settings, None));
    }

    #[test]
    fn missing_or_broken_files_give_the_defaults() {
        assert_eq!(
            load_from(&temp("missing").with_file_name("nope.toml")),
            (Settings::default(), None)
        );
        let path = temp("broken");
        std::fs::write(&path, "style = \"neon\"").unwrap();
        let (settings, warning) = load_from(&path);
        assert_eq!(settings, Settings::default());
        assert!(warning.is_some());
        std::fs::write(&path, "").unwrap();
        assert_eq!(
            load_from(&path),
            (Settings::default(), None),
            "an empty file is fine"
        );
    }
}
