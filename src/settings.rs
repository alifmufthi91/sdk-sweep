//! What the user can set, kept between starts.
use std::path::Path;
use std::{fs, io};

use glassloom::gpui::{WindowAppearance, set_app_appearance};
use serde::{Deserialize, Serialize};

const FILE: &str = "settings.json";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

impl Theme {
    pub const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];

    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: Theme,
    /// 0 is clear glass, 100 frosted.
    pub strength: f64,
    /// Solid panels instead of glass, for better readability or slow graphics.
    pub solid: bool,
    pub animations: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self { theme: Theme::System, strength: 10., solid: false, animations: true }
    }
}

impl Settings {
    /// The defaults if there is no file or it can't be used.
    pub fn load(folder: &Path) -> Self {
        let mut settings: Self = match fs::read_to_string(folder.join(FILE)) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
                log::warn!("the settings are not readable: {e}");
                Self::default()
            }),
            Err(e) => {
                if e.kind() != io::ErrorKind::NotFound {
                    log::warn!("could not read the settings: {e}");
                }
                Self::default()
            }
        };
        settings.strength = settings.strength.clamp(0., 100.);
        settings
    }

    pub fn save(&self, folder: &Path) -> io::Result<()> {
        fs::create_dir_all(folder)?;
        let new = folder.join("settings.new");
        fs::write(&new, serde_json::to_string_pretty(self)?)?;
        fs::rename(new, folder.join(FILE))
    }

    pub fn apply_theme(&self) {
        set_app_appearance(match self.theme {
            Theme::System => None,
            Theme::Light => Some(WindowAppearance::Light),
            Theme::Dark => Some(WindowAppearance::Dark),
        });
    }

    /// Whether to animate, which "Animation effects" in Windows can also turn off.
    pub fn motion(&self) -> bool {
        self.animations && windows_animates()
    }
}

pub fn windows_animates() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW,
    };
    let mut on = 1i32;
    // SAFETY: this query writes one BOOL to the address given.
    let read = unsafe {
        SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut on).cast(), 0)
    };
    read == 0 || on != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_a_restart_and_damage() {
        let dir = std::env::temp_dir().join(format!("sweep-settings-{}", std::process::id()));
        assert_eq!(Settings::load(&dir), Settings::default());
        let own = Settings { theme: Theme::Light, strength: 45., solid: true, animations: false };
        own.save(&dir).unwrap();
        assert_eq!(Settings::load(&dir), own);
        // A file from another version may lack some settings or go too far.
        fs::write(dir.join(FILE), r#"{"theme":"Dark","strength":900,"later":1}"#).unwrap();
        let read = Settings::load(&dir);
        assert_eq!((read.theme, read.strength, read.animations), (Theme::Dark, 100., true));
        fs::write(dir.join(FILE), "{").unwrap();
        assert_eq!(Settings::load(&dir), Settings::default());
        fs::remove_dir_all(&dir).unwrap();
    }
}
