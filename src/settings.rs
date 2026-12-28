use crate::pipeline::Mode;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub mode: Mode,
    pub sharpness: f32,
    pub multiplier: u32,
    /// Strength of the realism network, 0 turns it off.
    pub realism: f32,
}

impl Default for Profile {
    fn default() -> Self {
        Self { mode: Mode::Neural, sharpness: 0.3, multiplier: 2, realism: 0.0 }
    }
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct Hotkey {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// Win32 virtual key code.
    pub key: u32,
}

impl Hotkey {
    pub const fn ctrl_alt(key: u8) -> Self {
        Self { ctrl: true, alt: true, shift: false, key: key as u32 }
    }

    /// A bare letter would be swallowed from every program, so it needs a modifier; F keys do not.
    pub fn is_safe(&self) -> bool {
        self.ctrl || self.alt || (0x70..=0x7b).contains(&self.key)
    }

    pub fn label(&self) -> String {
        let mut parts = Vec::new();
        for (on, name) in [(self.ctrl, "Ctrl"), (self.alt, "Alt"), (self.shift, "Shift")] {
            if on {
                parts.push(name.to_string());
            }
        }
        parts.push(if (0x70..=0x7b).contains(&self.key) { format!("F{}", self.key - 0x6f) } else { (self.key as u8 as char).to_string() });
        parts.join("+")
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub default: Profile,
    /// Keyed by lowercase executable name.
    pub games: BTreeMap<String, Profile>,
    pub scale_key: Hotkey,
    pub framegen_key: Hotkey,
    pub show_meter: bool,
    /// GPU name, because indexes change when a card is added; None follows the fastest one.
    pub gpu: Option<String>,
    pub tray_notice_seen: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            default: Profile::default(),
            games: BTreeMap::new(),
            scale_key: Hotkey::ctrl_alt(b'S'),
            framegen_key: Hotkey::ctrl_alt(b'F'),
            show_meter: false,
            gpu: None,
            tray_notice_seen: false,
        }
    }
}

impl Config {
    fn path() -> PathBuf {
        // The override keeps automated tests away from the real settings.
        match std::env::var_os("MRISS_CONFIG") {
            Some(path) => path.into(),
            None => Self::folder("mriss"),
        }
    }

    fn folder(name: &str) -> PathBuf {
        PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join(name).join("config.json")
    }

    pub fn load() -> Self {
        let path = Self::path();
        let mut text = std::fs::read_to_string(&path);
        if text.is_err() && std::env::var_os("MRISS_CONFIG").is_none() {
            // Settings from when the program was called DLSS6.
            text = std::fs::read_to_string(Self::folder("dlss6"));
        }
        let Ok(text) = text else { return Self::default() };
        serde_json::from_str(&text).unwrap_or_else(|_| {
            // Keep the unreadable file so nothing the user set is silently lost.
            let _ = std::fs::rename(&path, path.with_extension("broken.json"));
            Self::default()
        })
    }

    pub fn save(&self) -> std::io::Result<()> {
        let path = Self::path();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let temp = path.with_extension("tmp");
        std::fs::write(&temp, serde_json::to_string_pretty(self)?)?;
        std::fs::rename(temp, path)
    }

    pub fn profile(&self, exe: &str) -> Profile {
        self.games.get(exe).copied().unwrap_or(self.default)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn game_profile_overrides_default() {
        let mut config = Config::default();
        config.games.insert("game.exe".into(), Profile { multiplier: 4, ..Default::default() });
        assert_eq!(config.profile("game.exe").multiplier, 4);
        assert_eq!(config.profile("other.exe"), config.default);
    }

    #[test]
    fn config_survives_round_trip_and_missing_fields() {
        let mut config = Config::default();
        config.games.insert("a.exe".into(), Profile { mode: Mode::Integer, sharpness: 0.7, multiplier: 1, realism: 0.5 });
        let text = serde_json::to_string(&config).unwrap();
        assert_eq!(serde_json::from_str::<Config>(&text).unwrap(), config);
        assert_eq!(serde_json::from_str::<Config>("{}").unwrap(), Config::default());
    }

    #[test]
    fn hotkey_labels_and_safety() {
        assert_eq!(Hotkey::ctrl_alt(b'S').label(), "Ctrl+Alt+S");
        assert_eq!(Hotkey { ctrl: false, alt: false, shift: true, key: 0x74 }.label(), "Shift+F5");
        assert!(!Hotkey { ctrl: false, alt: false, shift: true, key: b'S' as u32 }.is_safe());
    }
}
