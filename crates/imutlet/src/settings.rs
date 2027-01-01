//! The app's own settings, kept on this computer whatever vault is open: the theme,
//! the size of a note's text and of the scroll bars in a note. Settings of a vault
//! live in the vault.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::theme;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    /// The name of the theme shown.
    pub theme: String,
    /// The size of a note's body text, in pixels.
    pub font_size: f32,
    /// How thick a scroll bar in a note is, as under a table wider than the text, in
    /// pixels.
    pub scroll_bar_size: f32,
    /// Vaults opened lately, the latest first.
    pub recent_vaults: Vec<RecentVault>,
    /// Keys set for commands, by the command's action name, over the defaults. An
    /// empty one leaves the command without keys.
    pub hotkeys: std::collections::BTreeMap<String, String>,
}

/// A vault as it can be opened again: a folder's absolute path or an ssh:// URL,
/// with the arguments ssh was given for it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecentVault {
    pub target: String,
    pub ssh_args: Vec<String>,
}

/// How many recent vaults are kept.
const RECENT_VAULTS: usize = 20;

impl Default for AppSettings {
    fn default() -> Self {
        AppSettings {
            theme: theme::DEFAULT_THEME.to_string(),
            font_size: DEFAULT_FONT_SIZE,
            scroll_bar_size: DEFAULT_SCROLL_BAR_SIZE,
            recent_vaults: Vec::new(),
            hotkeys: Default::default(),
        }
    }
}

pub const DEFAULT_FONT_SIZE: f32 = 16.;
pub const DEFAULT_SCROLL_BAR_SIZE: f32 = 8.;
/// The thinnest and thickest a scroll bar in a note can be set to.
pub const SCROLL_BAR_SIZES: (f32, f32) = (4., 24.);

/// Where the settings of the app go on this OS.
pub(crate) fn config_dir() -> Option<PathBuf> {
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

    /// Puts a vault first among the recent ones.
    pub fn remember_vault(&mut self, vault: RecentVault) {
        self.recent_vaults.retain(|known| known.target != vault.target);
        self.recent_vaults.insert(0, vault);
        self.recent_vaults.truncate(RECENT_VAULTS);
    }

    /// Makes the theme follow these settings. A theme that cannot be found leaves
    /// the default one shown, and is told of.
    pub fn apply(&self) -> Result<(), String> {
        theme::set_text_scale(self.font_size / DEFAULT_FONT_SIZE);
        theme::set_scroll_bar_size(self.scroll_bar_size.clamp(SCROLL_BAR_SIZES.0, SCROLL_BAR_SIZES.1));
        theme::select(&self.theme)
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_written_before_a_setting_existed_get_its_default() {
        let settings: AppSettings = serde_json::from_str(r#"{"theme":"Tomorrow","font_size":18}"#).unwrap();
        assert_eq!((settings.font_size, settings.scroll_bar_size), (18., DEFAULT_SCROLL_BAR_SIZE));
    }
}
