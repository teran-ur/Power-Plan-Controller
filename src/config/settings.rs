use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Per-user configuration directory name under `%APPDATA%`.
pub const CONFIG_DIR_NAME: &str = "PowerPlanController";

/// Configuration JSON filename inside the config directory.
pub const CONFIG_FILE_NAME: &str = "settings.json";

/// Subdirectory holding portable custom icon overrides (`<guid>.ico`).
pub const ICONS_DIR_NAME: &str = "icons";

/// Optional marker file next to the executable that forces portable mode.
const PORTABLE_FLAG_FILE: &str = "portable.flag";

/// Current schema version for [`Settings`].
pub const CURRENT_CONFIG_VERSION: u32 = 1;

/// Small versioned user preferences persisted as JSON.
///
/// Never stores the active Windows power plan as authoritative state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub version: u32,
    pub start_minimized: bool,
    pub close_to_tray: bool,
    pub start_with_windows: bool,
    /// Maps normalized lowercase power plan GUIDs to custom icon filenames
    /// stored under the config directory's `icons/` folder.
    pub custom_icons: BTreeMap<String, String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: CURRENT_CONFIG_VERSION,
            start_minimized: true,
            close_to_tray: true,
            start_with_windows: false,
            custom_icons: BTreeMap::new(),
        }
    }
}

/// Parses settings JSON, falling back safely to defaults on malformed data
/// or unsupported schema versions.
pub fn parse_settings_json(content: &str) -> Settings {
    let Ok(mut parsed) = serde_json::from_str::<Settings>(content) else {
        return Settings::default();
    };

    if parsed.version == 0 || parsed.version > CURRENT_CONFIG_VERSION {
        return Settings::default();
    }

    parsed.version = CURRENT_CONFIG_VERSION;
    parsed
}

/// Returns the active configuration directory.
///
/// Uses the executable's directory (portable mode) when a sibling `settings.json`,
/// `icons/` folder, or `portable.flag` exists; otherwise falls back to
/// `%APPDATA%\PowerPlanController`.
pub fn config_dir() -> Option<PathBuf> {
    if let Ok(exe_path) = std::env::current_exe() {
        if let Some(exe_dir) = exe_path.parent() {
            if exe_dir.join(CONFIG_FILE_NAME).exists()
                || exe_dir.join(ICONS_DIR_NAME).exists()
                || exe_dir.join(PORTABLE_FLAG_FILE).exists()
            {
                return Some(exe_dir.to_path_buf());
            }
        }
    }

    let app_data = std::env::var_os("APPDATA")?;
    Some(PathBuf::from(app_data).join(CONFIG_DIR_NAME))
}

/// Returns the active `settings.json` path (portable sibling or `%APPDATA%`).
pub fn settings_path() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join(CONFIG_FILE_NAME))
}

/// Returns the active custom icons directory (`<config_dir>\icons`).
pub fn icons_dir() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join(ICONS_DIR_NAME))
}

/// Saves normalized `.ico` bytes to `<icons_dir>\<guid>.ico` and returns the
/// portable relative filename.
pub fn save_custom_icon_bytes(guid: &str, ico_bytes: &[u8]) -> Result<String, String> {
    let dir = icons_dir().ok_or_else(|| "config directory is unavailable".to_string())?;
    fs::create_dir_all(&dir).map_err(|err| format!("failed to create icons directory: {err}"))?;

    let filename = format!("{guid}.ico");
    let target = dir.join(&filename);
    fs::write(&target, ico_bytes).map_err(|err| format!("failed to write custom icon: {err}"))?;
    Ok(filename)
}

/// Removes a stored custom icon file inside `icons_dir()` (best-effort).
///
/// Only removes single-component filenames so relative traversal cannot escape `icons/`.
pub fn remove_custom_icon_file(filename: &str) {
    let rel = Path::new(filename);
    if rel.is_absolute() || rel.components().count() != 1 {
        return;
    }
    if let Some(dir) = icons_dir() {
        let _ = fs::remove_file(dir.join(rel));
    }
}

/// Resolves a stored custom icon value to a filesystem path.
pub fn resolve_custom_icon_path(stored_value: &str) -> Option<PathBuf> {
    let path = Path::new(stored_value);
    if path.is_absolute() {
        Some(path.to_path_buf())
    } else {
        icons_dir().map(|dir| dir.join(path))
    }
}

/// Loaded user preferences along with whether this is the first launch
/// (i.e. no settings file existed yet).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedSettings {
    pub settings: Settings,
    pub is_first_launch: bool,
}

/// Loads settings from `path`, reporting `is_first_launch: true` when the file
/// does not exist yet. Falls back to defaults when unreadable or malformed.
pub fn load_from_path_with_status(path: &Path) -> LoadedSettings {
    if !path.exists() {
        return LoadedSettings {
            settings: Settings::default(),
            is_first_launch: true,
        };
    }

    let settings = match fs::read_to_string(path) {
        Ok(content) => parse_settings_json(&content),
        Err(_) => Settings::default(),
    };
    LoadedSettings {
        settings,
        is_first_launch: false,
    }
}

/// Writes settings to `path`, creating parent directories when needed.
pub fn save_to_path(path: &Path, settings: &Settings) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| format!("failed to create config directory: {err}"))?;
    }

    let mut normalized = settings.clone();
    normalized.version = CURRENT_CONFIG_VERSION;
    let json = serde_json::to_string_pretty(&normalized)
        .map_err(|err| format!("failed to serialize settings: {err}"))?;
    fs::write(path, json).map_err(|err| format!("failed to write settings file: {err}"))?;
    Ok(())
}

/// Loads user preferences from the default per-user configuration location,
/// along with whether the file existed yet.
pub fn load_with_status() -> LoadedSettings {
    settings_path()
        .map(|path| load_from_path_with_status(&path))
        .unwrap_or(LoadedSettings {
            settings: Settings::default(),
            is_first_launch: true,
        })
}

/// Saves user preferences to the default per-user configuration location.
pub fn save(settings: &Settings) -> Result<(), String> {
    let path =
        settings_path().ok_or_else(|| "APPDATA environment variable is not set".to_string())?;
    save_to_path(&path, settings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn defaults_match_specification() {
        let defaults = Settings::default();
        assert_eq!(defaults.version, CURRENT_CONFIG_VERSION);
        assert!(defaults.start_minimized);
        assert!(defaults.close_to_tray);
        assert!(!defaults.start_with_windows);
    }

    #[test]
    fn parses_valid_and_partial_json() {
        let full = r#"{
            "version": 1,
            "start_minimized": false,
            "close_to_tray": false,
            "start_with_windows": true
        }"#;
        assert_eq!(
            parse_settings_json(full),
            Settings {
                version: 1,
                start_minimized: false,
                close_to_tray: false,
                start_with_windows: true,
                custom_icons: BTreeMap::new(),
            }
        );

        let partial = r#"{ "start_minimized": false }"#;
        assert_eq!(
            parse_settings_json(partial),
            Settings {
                version: 1,
                start_minimized: false,
                close_to_tray: true,
                start_with_windows: false,
                custom_icons: BTreeMap::new(),
            }
        );
    }

    #[test]
    fn falls_back_to_defaults_for_malformed_or_unsupported_versions() {
        assert_eq!(parse_settings_json("{ not valid json"), Settings::default());
        assert_eq!(
            parse_settings_json(r#"{ "version": 0, "start_minimized": false }"#),
            Settings::default()
        );
        assert_eq!(
            parse_settings_json(r#"{ "version": 99, "start_minimized": false }"#),
            Settings::default()
        );
    }

    #[test]
    fn detects_first_launch_and_saves_and_loads_round_trip() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos();
        let temp_dir = std::env::temp_dir().join(format!("ppc-settings-test-{stamp}"));
        let file_path = temp_dir.join(CONFIG_FILE_NAME);

        let initial = load_from_path_with_status(&file_path);
        assert!(initial.is_first_launch);
        assert!(initial.settings.start_minimized);

        let custom = Settings {
            version: 1,
            start_minimized: false,
            close_to_tray: true,
            start_with_windows: true,
            custom_icons: BTreeMap::new(),
        };
        save_to_path(&file_path, &custom).expect("save succeeds");
        let reloaded = load_from_path_with_status(&file_path);
        assert!(!reloaded.is_first_launch);
        assert_eq!(reloaded.settings, custom);

        let _ = fs::remove_dir_all(&temp_dir);
    }
}
