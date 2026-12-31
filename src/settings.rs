use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use tracing::{debug, info};

use crate::constants::{DEFAULT_LANG, PriorityMode};

/// Settings stored in the settings file
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SettingsFile {
    pub proxy: Option<String>,
    pub language: String,
    // Older releases reject the entire settings file if this field is absent.
    pub dark_mode: bool,
    pub exclude: HashSet<String>,
    pub priority: Vec<String>,
    pub autostart_tray: bool,
    pub connection_quality: u8,
    pub tray_notifications: bool,
    pub check_for_updates: bool,
    pub auto_claim: bool,
    pub background_mining: bool,
    pub enable_badges_emotes: bool,
    pub available_drops_check: bool,
    pub priority_mode: PriorityMode,
}

impl Default for SettingsFile {
    fn default() -> Self {
        Self {
            proxy: None,
            language: DEFAULT_LANG.to_string(),
            dark_mode: false,
            exclude: HashSet::new(),
            priority: Vec::new(),
            autostart_tray: false,
            connection_quality: 1,
            tray_notifications: true,
            check_for_updates: true,
            auto_claim: true,
            background_mining: false,
            enable_badges_emotes: false,
            available_drops_check: false,
            priority_mode: PriorityMode::PriorityOnly,
        }
    }
}

/// Command-line arguments
#[derive(Debug, Clone)]
pub struct ParsedArgs {
    pub log: bool,
    pub tray: bool,
    pub dump: bool,
    pub debug_ws: u8,
    pub debug_gql: u8,
    pub logging_level: u8,
}

impl Default for ParsedArgs {
    fn default() -> Self {
        Self {
            log: false,
            tray: false,
            dump: false,
            debug_ws: 0,
            debug_gql: 0,
            logging_level: 2, // INFO
        }
    }
}

/// Main settings structure combining args and settings file
#[derive(Clone)]
pub struct Settings {
    settings: SettingsFile,
    args: ParsedArgs,
    altered: bool,
    settings_path: Option<PathBuf>,
}

impl Settings {
    pub fn new(args: ParsedArgs) -> Self {
        let settings_path = crate::paths::data_dir().map(|dir| dir.join("settings.json"));
        let settings = settings_path.as_ref().map(Self::load_settings_file).unwrap_or_default();
        Self {
            settings,
            args,
            altered: false,
            settings_path,
        }
    }

    pub fn load() -> Self {
        Self::new(ParsedArgs::default())
    }

    fn load_settings_file(path: &PathBuf) -> SettingsFile {
        if path.exists() {
            match fs::read_to_string(path) {
                Ok(content) => {
                    match serde_json::from_str(&content) {
                        Ok(settings) => {
                            info!("Loaded settings from {:?}", path);
                            settings
                        }
                        Err(e) => {
                            debug!("Failed to parse settings file: {}, using defaults", e);
                            SettingsFile::default()
                        }
                    }
                }
                Err(e) => {
                    debug!("Failed to read settings file: {}, using defaults", e);
                    SettingsFile::default()
                }
            }
        } else {
            debug!("Settings file not found at {:?}, using defaults", path);
            SettingsFile::default()
        }
    }

    pub fn save(&mut self, force: bool) -> Result<(), Box<dyn std::error::Error>> {
        if !self.altered && !force {
            return Ok(());
        }

        let path = self.settings_path.as_ref()
            .ok_or_else(|| std::io::Error::other("Could not locate the user data directory"))?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }

        let content = serde_json::to_string_pretty(&self.settings)?;
        crate::utils::write_private(path, content.as_bytes())?;
        
        self.altered = false;
        info!("Saved settings to {:?}", path);
        Ok(())
    }

    pub fn alter(&mut self) {
        self.altered = true;
    }

    // Getters for settings file properties
    pub fn proxy(&self) -> Option<&str> {
        self.settings.proxy.as_deref()
    }

    pub fn language(&self) -> &str {
        &self.settings.language
    }

    pub fn dark_mode(&self) -> bool {
        self.settings.dark_mode
    }

    pub fn exclude(&self) -> &HashSet<String> {
        &self.settings.exclude
    }

    pub fn priority(&self) -> &[String] {
        &self.settings.priority
    }

    pub fn autostart_tray(&self) -> bool {
        self.settings.autostart_tray
    }

    pub fn connection_quality(&self) -> u8 {
        self.settings.connection_quality
    }

    pub fn background_mining(&self) -> bool {
        self.settings.background_mining
    }

    pub fn set_background_mining(&mut self, value: bool) {
        self.settings.background_mining = value;
        self.alter();
    }

    pub fn tray_notifications(&self) -> bool {
        self.settings.tray_notifications
    }

    pub fn check_for_updates(&self) -> bool {
        self.settings.check_for_updates
    }

    pub fn auto_claim(&self) -> bool {
        self.settings.auto_claim
    }

    pub fn enable_badges_emotes(&self) -> bool {
        self.settings.enable_badges_emotes
    }

    pub fn available_drops_check(&self) -> bool {
        self.settings.available_drops_check
    }

    pub fn priority_mode(&self) -> PriorityMode {
        self.settings.priority_mode
    }

    // Setters for settings file properties
    pub fn set_proxy(&mut self, proxy: Option<String>) {
        self.settings.proxy = proxy;
        self.alter();
    }

    pub fn set_language(&mut self, language: String) {
        self.settings.language = language;
        self.alter();
    }

    pub fn set_dark_mode(&mut self, dark_mode: bool) {
        self.settings.dark_mode = dark_mode;
        self.alter();
    }

    pub fn set_exclude(&mut self, exclude: HashSet<String>) {
        self.settings.exclude = exclude;
        self.alter();
    }

    pub fn set_priority(&mut self, priority: Vec<String>) {
        self.settings.priority = priority;
        self.alter();
    }

    pub fn set_autostart_tray(&mut self, autostart_tray: bool) {
        self.settings.autostart_tray = autostart_tray;
        self.alter();
    }

    pub fn set_connection_quality(&mut self, connection_quality: u8) {
        self.settings.connection_quality = connection_quality;
        self.alter();
    }

    pub fn set_tray_notifications(&mut self, tray_notifications: bool) {
        self.settings.tray_notifications = tray_notifications;
        self.alter();
    }

    pub fn set_check_for_updates(&mut self, value: bool) {
        self.settings.check_for_updates = value;
        self.alter();
    }

    pub fn set_auto_claim(&mut self, auto_claim: bool) {
        self.settings.auto_claim = auto_claim;
        self.alter();
    }

    pub fn set_enable_badges_emotes(&mut self, enable_badges_emotes: bool) {
        self.settings.enable_badges_emotes = enable_badges_emotes;
        self.alter();
    }

    pub fn set_available_drops_check(&mut self, available_drops_check: bool) {
        self.settings.available_drops_check = available_drops_check;
        self.alter();
    }

    pub fn set_priority_mode(&mut self, priority_mode: PriorityMode) {
        self.settings.priority_mode = priority_mode;
        self.alter();
    }

    // Getters for args properties
    pub fn log(&self) -> bool {
        self.args.log
    }

    pub fn tray(&self) -> bool {
        self.args.tray
    }

    pub fn dump(&self) -> bool {
        self.args.dump
    }

    pub fn debug_ws(&self) -> u8 {
        self.args.debug_ws
    }

    pub fn debug_gql(&self) -> u8 {
        self.args.debug_gql
    }

    pub fn logging_level(&self) -> u8 {
        self.args.logging_level
    }

    // Utility methods
    pub fn add_to_exclude(&mut self, channel: String) {
        self.settings.exclude.insert(channel);
        self.alter();
    }

    pub fn remove_from_exclude(&mut self, channel: &str) {
        self.settings.exclude.remove(channel);
        self.alter();
    }

    pub fn is_excluded(&self, channel: &str) -> bool {
        self.settings.exclude.contains(channel)
    }

    pub fn add_to_priority(&mut self, channel: String) {
        if !self.settings.priority.contains(&channel) {
            self.settings.priority.push(channel);
            self.alter();
        }
    }

    pub fn remove_from_priority(&mut self, channel: &str) {
        self.settings.priority.retain(|c| c != channel);
        self.alter();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_dark_mode_preserves_priorities_and_auto_claim_opt_out() {
        let mut saved = serde_json::to_value(SettingsFile::default()).unwrap();
        saved.as_object_mut().unwrap().remove("dark_mode");
        saved["priority"] = serde_json::json!(["Example"]);
        saved["auto_claim"] = false.into();

        let loaded: SettingsFile = serde_json::from_value(saved).unwrap();
        assert_eq!(loaded.priority, ["Example"]);
        assert!(!loaded.auto_claim);
        assert_eq!(serde_json::to_value(loaded).unwrap()["dark_mode"], false);
    }

    #[test]
    fn partial_settings_keep_explicit_values_and_use_normal_defaults() {
        let loaded: SettingsFile = serde_json::from_value(serde_json::json!({
            "dark_mode": true,
            "tray_notifications": false
        }))
        .unwrap();
        assert!(loaded.dark_mode);
        assert!(!loaded.tray_notifications);
        assert!(loaded.auto_claim);
        assert_eq!(loaded.connection_quality, 1);
    }

    #[test]
    fn older_profiles_enable_update_checks_without_resetting_preferences() {
        let mut loaded: SettingsFile = serde_json::from_value(serde_json::json!({
            "priority": ["Example"], "tray_notifications": false, "auto_claim": false
        }))
        .unwrap();
        assert!(loaded.check_for_updates);
        loaded.check_for_updates = false;
        let saved = serde_json::to_value(loaded).unwrap();
        let restored: SettingsFile = serde_json::from_value(saved).unwrap();
        assert!(!restored.check_for_updates);
        assert_eq!(restored.priority, ["Example"]);
        assert!(!restored.tray_notifications);
        assert!(!restored.auto_claim);
    }

    #[test]
    fn auto_claim_defaults_on_for_new_and_existing_users_and_persists_opt_out() {
        let defaults = SettingsFile::default();
        assert!(defaults.auto_claim);
        let mut legacy = serde_json::to_value(defaults).unwrap();
        legacy.as_object_mut().unwrap().remove("auto_claim");
        legacy["connection_quality"] = serde_json::json!(3);
        let mut settings: SettingsFile = serde_json::from_value(legacy).unwrap();
        assert!(settings.auto_claim);
        assert_eq!(settings.connection_quality, 3);
        settings.auto_claim = false;
        let saved = serde_json::to_string(&settings).unwrap();
        let restored: SettingsFile = serde_json::from_str(&saved).unwrap();
        assert!(!restored.auto_claim);
    }
}
