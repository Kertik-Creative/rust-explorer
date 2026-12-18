use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::core::snapshot::{SortColumn, SortOrder, ViewMode};
use crate::shell::known_folders::read_windows_explorer_defaults;

/// Per-folder view and sorting preferences.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FolderViewPrefs {
    pub view_mode: ViewMode,
    pub sort_col: SortColumn,
    pub sort_order: SortOrder,
}

/// Configuration for a locally shared folder exposed over the LAN.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedFolderConfig {
    pub share_id: String,
    pub path: PathBuf,
    pub name: String,
    pub writable: bool,
    pub pin: Option<String>,
}

fn default_true() -> bool {
    true
}

/// Application-local configuration persisted under `%APPDATA%\rust-explorer\config.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub show_hidden: bool,
    pub show_extensions: bool,
    pub show_details_pane: bool,
    pub nav_pane_width_dip: f32,
    pub details_pane_width_dip: f32,
    pub pinned_folders: Vec<PathBuf>,
    pub folder_prefs: HashMap<String, FolderViewPrefs>,
    pub shared_folders: Vec<SharedFolderConfig>,
    #[serde(default = "default_true")]
    pub check_updates_on_startup: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            show_hidden: false,
            show_extensions: false,
            show_details_pane: false,
            nav_pane_width_dip: 220.0,
            details_pane_width_dip: 280.0,
            pinned_folders: Vec::new(),
            folder_prefs: HashMap::new(),
            shared_folders: Vec::new(),
            check_updates_on_startup: true,
        }
    }
}

impl AppConfig {
    /// Returns the default configuration file path: `%APPDATA%\rust-explorer\config.json`.
    pub fn default_config_path() -> PathBuf {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            if !appdata.is_empty() {
                return PathBuf::from(appdata)
                    .join("rust-explorer")
                    .join("config.json");
            }
        }
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            if !profile.is_empty() {
                return PathBuf::from(profile)
                    .join("AppData")
                    .join("Roaming")
                    .join("rust-explorer")
                    .join("config.json");
            }
        }
        PathBuf::from("rust-explorer-config.json")
    }

    /// Loads configuration from a JSON file at `path`.
    pub fn load_from_path(path: &Path) -> io::Result<Self> {
        let raw = std::fs::read_to_string(path)?;
        serde_json::from_str(&raw).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }

    /// Persists configuration as pretty JSON to `path`, creating parent directories as needed.
    pub fn save_to_path(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let mut tmp_os = path.as_os_str().to_os_string();
        tmp_os.push(".tmp");
        let tmp_path = PathBuf::from(tmp_os);
        std::fs::write(&tmp_path, json)?;
        if let Err(err) = std::fs::rename(&tmp_path, path) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(err);
        }
        Ok(())
    }

    /// Loads `%APPDATA%\rust-explorer\config.json` or initializes from read-only Windows Explorer
    /// defaults on first launch (persisting app-local config without modifying Windows registry).
    pub fn load_default_or_init() -> Self {
        let path = Self::default_config_path();
        if let Ok(cfg) = Self::load_from_path(&path) {
            return cfg;
        }
        let (show_hidden, show_extensions) = read_windows_explorer_defaults();
        let cfg = Self {
            show_hidden,
            show_extensions,
            ..Self::default()
        };
        if !path.exists() {
            let _ = cfg.save_to_path(&path);
        }
        cfg
    }

    /// Returns the view/sort preferences for `loc_key`, falling back to global defaults.
    pub fn view_for(&self, loc_key: &str) -> FolderViewPrefs {
        self.folder_prefs.get(loc_key).copied().unwrap_or_default()
    }

    /// Sets per-folder view/sort preferences for `loc_key`.
    pub fn set_view_for(&mut self, loc_key: impl Into<String>, prefs: FolderViewPrefs) {
        self.folder_prefs.insert(loc_key.into(), prefs);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_config_roundtrip_and_per_folder_override() {
        let dir = tempfile::tempdir().expect("create tempdir");
        let cfg_path = dir.path().join("rust-explorer").join("config.json");

        let mut prefs = HashMap::new();
        let projects_prefs = FolderViewPrefs {
            view_mode: ViewMode::LargeIcons,
            sort_col: SortColumn::DateModified,
            sort_order: SortOrder::Descending,
        };
        prefs.insert("C:\\Projects".to_string(), projects_prefs);

        let cfg = AppConfig {
            show_hidden: true,
            show_extensions: true,
            show_details_pane: true,
            nav_pane_width_dip: 245.0,
            details_pane_width_dip: 310.0,
            pinned_folders: vec![PathBuf::from("C:\\Projects"), PathBuf::from("D:\\Media")],
            folder_prefs: prefs,
            shared_folders: vec![SharedFolderConfig {
                share_id: "testshare1".to_string(),
                path: PathBuf::from("C:\\Projects"),
                name: "Projects".to_string(),
                writable: true,
                pin: Some("123456".to_string()),
            }],
            check_updates_on_startup: true,
        };

        cfg.save_to_path(&cfg_path).expect("save config");
        let loaded = AppConfig::load_from_path(&cfg_path).expect("load config");
        assert_eq!(loaded, cfg);

        // Verify unknown keys in config.json are gracefully ignored.
        let raw = std::fs::read_to_string(&cfg_path).expect("read config json");
        let mut json_val: serde_json::Value = serde_json::from_str(&raw).expect("parse json");
        json_val
            .as_object_mut()
            .expect("root object")
            .insert("unknown_future_key".to_string(), serde_json::json!(42));
        std::fs::write(&cfg_path, serde_json::to_string_pretty(&json_val).unwrap())
            .expect("write augmented json");

        let reloaded = AppConfig::load_from_path(&cfg_path).expect("load with unknown key");
        assert_eq!(reloaded, cfg);
        assert_eq!(reloaded.view_for("C:\\Projects"), projects_prefs);
        assert_eq!(
            reloaded.view_for("C:\\Unconfigured"),
            FolderViewPrefs::default()
        );

        // Partial JSON also falls back cleanly to AppConfig defaults.
        let partial_path = dir.path().join("partial.json");
        std::fs::write(&partial_path, "{}").expect("write empty json object");
        let partial = AppConfig::load_from_path(&partial_path).expect("load partial json");
        assert_eq!(partial, AppConfig::default());
    }
}
