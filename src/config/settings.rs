use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Per-user configuration directory name under `%APPDATA%`.
pub const CONFIG_DIR_NAME: &str = "PowerPlanController";

/// Configuration JSON filename inside `%APPDATA%\PowerPlanController`.
pub const CONFIG_FILE_NAME: &str = "settings.json";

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
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: CURRENT_CONFIG_VERSION,
            start_minimized: true,
            close_to_tray: true,
            start_with_windows: false,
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

/// Returns `%APPDATA%\PowerPlanController\settings.json`, if `APPDATA` is set.
pub fn settings_path() -> Option<PathBuf> {
    let app_data = std::env::var_os("APPDATA")?;
    Some(
        PathBuf::from(app_data)
            .join(CONFIG_DIR_NAME)
            .join(CONFIG_FILE_NAME),
    )
}

/// Loads settings from `path`, falling back to defaults when missing, unreadable,
/// or malformed.
pub fn load_from_path(path: &Path) -> Settings {
    match fs::read_to_string(path) {
        Ok(content) => parse_settings_json(&content),
        Err(_) => Settings::default(),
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

/// Loads user preferences from the default per-user configuration location.
pub fn load() -> Settings {
    settings_path()
        .map(|path| load_from_path(&path))
        .unwrap_or_default()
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
    fn saves_and_loads_round_trip() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos();
        let temp_dir = std::env::temp_dir().join(format!("ppc-settings-test-{stamp}"));
        let file_path = temp_dir.join(CONFIG_FILE_NAME);

        let custom = Settings {
            version: 1,
            start_minimized: false,
            close_to_tray: true,
            start_with_windows: true,
        };
        save_to_path(&file_path, &custom).expect("save succeeds");
        assert_eq!(load_from_path(&file_path), custom);

        let _ = fs::remove_dir_all(&temp_dir);
    }
}
