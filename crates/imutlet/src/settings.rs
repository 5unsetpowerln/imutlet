//! The app's own settings, kept on this computer whatever vault is open: the theme
//! and the size of a note's text. Settings of a vault live in the vault.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::theme;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub light: bool,
    /// The size of a note's body text, in pixels.
    pub font_size: f32,
}

impl Default for AppSettings {
    fn default() -> Self {
        AppSettings { light: false, font_size: DEFAULT_FONT_SIZE }
    }
}

pub const DEFAULT_FONT_SIZE: f32 = 16.;

/// Where the settings of the app go on this OS.
fn config_dir() -> Option<PathBuf> {
    let home = || std::env::var_os("HOME").map(PathBuf::from);
    let dir = if cfg!(target_os = "windows") {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        home().map(|home| home.join("Library/Application Support"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|dir| dir.is_absolute()).or_else(|| home().map(|home| home.join(".config")))
    };
    dir.map(|dir| dir.join("imutlet"))
}

fn settings_path() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join("settings.json"))
}

impl AppSettings {
    pub fn load() -> AppSettings {
        settings_path()
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        let path = settings_path().ok_or("no folder for settings on this system")?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|error| error.to_string())?;
        }
        let bytes = serde_json::to_vec_pretty(self).map_err(|error| error.to_string())?;
        std::fs::write(&path, bytes).map_err(|error| format!("{}: {error}", path.display()))
    }

    /// Makes the theme follow these settings.
    pub fn apply(&self) {
        theme::set_light(self.light);
        theme::set_text_scale(self.font_size / DEFAULT_FONT_SIZE);
    }
}
