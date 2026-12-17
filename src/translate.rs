use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use tracing::{info, warn};

use crate::constants::DEFAULT_LANG;

/// Translation data structure
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Translation {
    pub language_name: String,
    pub status: StatusMessages,
    pub browser: BrowserMessages,
    pub login: LoginMessages,
    pub error: ErrorMessages,
    pub gui: GuiMessages,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatusMessages {
    pub terminated: String,
    pub watching: String,
    pub goes_online: String,
    pub goes_offline: String,
    pub claimed_drop: String,
    pub no_channel: String,
    pub no_campaign: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrowserMessages {
    pub startup: String,
    pub login_to_complete: String,
    pub no_token: String,
    pub closed_window: String,
    pub not_found: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoginMessages {
    pub browser: BrowserMessages,
    pub error_code: String,
    pub unexpected_content: String,
    pub email_code_required: String,
    pub twofa_code_required: String,
    pub incorrect_login_pass: String,
    pub incorrect_email_code: String,
    pub incorrect_twofa_code: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ErrorMessages {
    pub captcha: String,
    pub no_connection: String,
    pub site_down: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuiMessages {
    pub status: GuiStatus,
    pub tabs: GuiTabs,
    pub tray: GuiTray,
    pub login_form: GuiLoginForm,
    pub websocket: GuiWebsocket,
    pub progress: GuiProgress,
    pub channels: GuiChannels,
    pub inventory: GuiInventory,
    pub settings: GuiSettings,
    pub help: GuiHelp,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuiStatus {
    pub name: String,
    pub idle: String,
    pub exiting: String,
    pub terminated: String,
    pub cleanup: String,
    pub gathering: String,
    pub switching: String,
    pub fetching_inventory: String,
    pub fetching_campaigns: String,
    pub adding_campaigns: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuiTabs {
    pub main: String,
    pub inventory: String,
    pub settings: String,
    pub help: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuiTray {
    pub notification_title: String,
    pub minimize: String,
    pub show: String,
    pub quit: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuiLoginForm {
    pub name: String,
    pub labels: String,
    pub logging_in: String,
    pub logged_in: String,
    pub logged_out: String,
    pub request: String,
    pub required: String,
    pub username: String,
    pub password: String,
    pub twofa_code: String,
    pub button: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuiWebsocket {
    pub name: String,
    pub websocket: String,
    pub initializing: String,
    pub connected: String,
    pub disconnected: String,
    pub connecting: String,
    pub disconnecting: String,
    pub reconnecting: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuiProgress {
    pub name: String,
    pub drop: String,
    pub game: String,
    pub campaign: String,
    pub remaining: String,
    pub drop_progress: String,
    pub campaign_progress: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuiChannels {
    pub name: String,
    pub switch: String,
    pub online: String,
    pub pending: String,
    pub offline: String,
    pub headings: GuiChannelHeadings,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuiChannelHeadings {
    pub channel: String,
    pub status: String,
    pub game: String,
    pub viewers: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuiInventory {
    pub name: String,
    pub filter: GuiInvFilter,
    pub status: GuiInvStatus,
    pub starts: String,
    pub ends: String,
    pub allowed_channels: String,
    pub all_channels: String,
    pub and_more: String,
    pub percent_progress: String,
    pub minutes_progress: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuiInvFilter {
    pub name: String,
    pub show: String,
    pub not_linked: String,
    pub upcoming: String,
    pub expired: String,
    pub excluded: String,
    pub finished: String,
    pub refresh: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuiInvStatus {
    pub linked: String,
    pub not_linked: String,
    pub active: String,
    pub expired: String,
    pub upcoming: String,
    pub claimed: String,
    pub ready_to_claim: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuiSettings {
    pub name: String,
    pub general: GuiSettingsGeneral,
    pub advanced: GuiSettingsAdvanced,
    pub priority_modes: GuiPriorityModes,
    pub game_name: String,
    pub priority: String,
    pub exclude: String,
    pub reload: String,
    pub reload_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuiSettingsGeneral {
    pub name: String,
    pub autostart: String,
    pub tray: String,
    pub tray_notifications: String,
    pub dark_mode: String,
    pub priority_mode: String,
    pub proxy: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuiSettingsAdvanced {
    pub name: String,
    pub warning: String,
    pub warning_text: String,
    pub enable_badges_emotes: String,
    pub available_drops_check: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuiPriorityModes {
    pub priority_only: String,
    pub ending_soonest: String,
    pub low_availability: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuiHelp {
    pub name: String,
    pub links: GuiHelpLinks,
    pub how_it_works: String,
    pub how_it_works_text: String,
    pub getting_started: String,
    pub getting_started_text: String,
    pub invalidate: GuiInvalidate,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuiHelpLinks {
    pub name: String,
    pub inventory: String,
    pub campaigns: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuiInvalidate {
    pub button: String,
    pub text: String,
}

/// Translator for handling multiple languages
pub struct Translator {
    langs: Vec<String>,
    translation: Translation,
    lang_path: PathBuf,
}

impl Default for Translator {
    fn default() -> Self {
        Self::new()
    }
}

impl Translator {
    pub fn new() -> Self {
        let lang_path = Self::get_lang_path();
        
        // Start with default translation
        let mut translation = Self::default_translation();
        translation.language_name = DEFAULT_LANG.to_string();
        
        // Load available translation names
        let mut langs = Self::load_available_languages(&lang_path);
        
        // Remove default language if present and add it to the front
        langs.retain(|l| l != DEFAULT_LANG);
        langs.insert(0, DEFAULT_LANG.to_string());
        
        Self {
            langs,
            translation,
            lang_path,
        }
    }

    fn get_lang_path() -> PathBuf {
        if let Ok(data_dir) = std::env::var("XDG_DATA_HOME") {
            PathBuf::from(data_dir).join("twitch-miner").join("lang")
        } else if let Ok(home) = std::env::var("HOME") {
            PathBuf::from(home)
                .join(".local")
                .join("share")
                .join("twitch-miner")
                .join("lang")
        } else {
            PathBuf::from("lang")
        }
    }

    fn load_available_languages(lang_path: &PathBuf) -> Vec<String> {
        let mut langs = Vec::new();
        
        if let Ok(entries) = fs::read_dir(lang_path) {
            for entry in entries.flatten() {
                if let Some(path) = entry.path().to_str() {
                    if path.ends_with(".json") {
                        if let Some(stem) = PathBuf::from(path).file_stem() {
                            if let Some(lang) = stem.to_str() {
                                langs.push(lang.to_string());
                            }
                        }
                    }
                }
            }
        }
        
        langs.sort();
        langs
    }

    fn default_translation() -> Translation {
        // Simplified default translation - in a real implementation, this would be the full default_translation from translate.py
        Translation {
            language_name: DEFAULT_LANG.to_string(),
            status: StatusMessages {
                terminated: "Terminated".to_string(),
                watching: "Watching".to_string(),
                goes_online: "goes online".to_string(),
                goes_offline: "goes offline".to_string(),
                claimed_drop: "claimed drop".to_string(),
                no_channel: "No channels available".to_string(),
                no_campaign: "No campaigns available".to_string(),
            },
            browser: BrowserMessages {
                startup: "Starting browser...".to_string(),
                login_to_complete: "Please login to complete authentication".to_string(),
                no_token: "No token found".to_string(),
                closed_window: "Browser window closed".to_string(),
                not_found: "Browser not found".to_string(),
            },
            login: LoginMessages {
                browser: BrowserMessages {
                    startup: "Starting browser...".to_string(),
                    login_to_complete: "Please login to complete authentication".to_string(),
                    no_token: "No token found".to_string(),
                    closed_window: "Browser window closed".to_string(),
                    not_found: "Browser not found".to_string(),
                },
                error_code: "Error code: {}".to_string(),
                unexpected_content: "Unexpected content".to_string(),
                email_code_required: "Email code required".to_string(),
                twofa_code_required: "2FA code required".to_string(),
                incorrect_login_pass: "Incorrect username or password".to_string(),
                incorrect_email_code: "Incorrect email code".to_string(),
                incorrect_twofa_code: "Incorrect 2FA code".to_string(),
            },
            error: ErrorMessages {
                captcha: "Captcha required".to_string(),
                no_connection: "No connection".to_string(),
                site_down: "Site is down".to_string(),
            },
            gui: GuiMessages {
                status: GuiStatus {
                    name: "Status".to_string(),
                    idle: "Idle".to_string(),
                    exiting: "Exiting".to_string(),
                    terminated: "Terminated".to_string(),
                    cleanup: "Cleanup".to_string(),
                    gathering: "Gathering".to_string(),
                    switching: "Switching".to_string(),
                    fetching_inventory: "Fetching inventory".to_string(),
                    fetching_campaigns: "Fetching campaigns".to_string(),
                    adding_campaigns: "Adding campaigns".to_string(),
                },
                tabs: GuiTabs {
                    main: "Main".to_string(),
                    inventory: "Inventory".to_string(),
                    settings: "Settings".to_string(),
                    help: "Help".to_string(),
                },
                tray: GuiTray {
                    notification_title: "Twitch Drops Miner".to_string(),
                    minimize: "Minimize".to_string(),
                    show: "Show".to_string(),
                    quit: "Quit".to_string(),
                },
                login_form: GuiLoginForm {
                    name: "Login".to_string(),
                    labels: "Labels".to_string(),
                    logging_in: "Logging in...".to_string(),
                    logged_in: "Logged in".to_string(),
                    logged_out: "Logged out".to_string(),
                    request: "Request".to_string(),
                    required: "Required".to_string(),
                    username: "Username".to_string(),
                    password: "Password".to_string(),
                    twofa_code: "2FA Code".to_string(),
                    button: "Login".to_string(),
                },
                websocket: GuiWebsocket {
                    name: "Websocket".to_string(),
                    websocket: "Websocket".to_string(),
                    initializing: "Initializing".to_string(),
                    connected: "Connected".to_string(),
                    disconnected: "Disconnected".to_string(),
                    connecting: "Connecting".to_string(),
                    disconnecting: "Disconnecting".to_string(),
                    reconnecting: "Reconnecting".to_string(),
                },
                progress: GuiProgress {
                    name: "Progress".to_string(),
                    drop: "Drop".to_string(),
                    game: "Game".to_string(),
                    campaign: "Campaign".to_string(),
                    remaining: "Remaining".to_string(),
                    drop_progress: "Drop Progress".to_string(),
                    campaign_progress: "Campaign Progress".to_string(),
                },
                channels: GuiChannels {
                    name: "Channels".to_string(),
                    switch: "Switch".to_string(),
                    online: "Online".to_string(),
                    pending: "Pending".to_string(),
                    offline: "Offline".to_string(),
                    headings: GuiChannelHeadings {
                        channel: "Channel".to_string(),
                        status: "Status".to_string(),
                        game: "Game".to_string(),
                        viewers: "Viewers".to_string(),
                    },
                },
                inventory: GuiInventory {
                    name: "Inventory".to_string(),
                    filter: GuiInvFilter {
                        name: "Filter".to_string(),
                        show: "Show".to_string(),
                        not_linked: "Not Linked".to_string(),
                        upcoming: "Upcoming".to_string(),
                        expired: "Expired".to_string(),
                        excluded: "Excluded".to_string(),
                        finished: "Finished".to_string(),
                        refresh: "Refresh".to_string(),
                    },
                    status: GuiInvStatus {
                        linked: "Linked".to_string(),
                        not_linked: "Not Linked".to_string(),
                        active: "Active".to_string(),
                        expired: "Expired".to_string(),
                        upcoming: "Upcoming".to_string(),
                        claimed: "Claimed".to_string(),
                        ready_to_claim: "Ready to Claim".to_string(),
                    },
                    starts: "Starts".to_string(),
                    ends: "Ends".to_string(),
                    allowed_channels: "Allowed Channels".to_string(),
                    all_channels: "All Channels".to_string(),
                    and_more: "and {} more".to_string(),
                    percent_progress: "{}%".to_string(),
                    minutes_progress: "{}/{} minutes".to_string(),
                },
                settings: GuiSettings {
                    name: "Settings".to_string(),
                    general: GuiSettingsGeneral {
                        name: "General".to_string(),
                        autostart: "Autostart".to_string(),
                        tray: "Tray".to_string(),
                        tray_notifications: "Tray Notifications".to_string(),
                        dark_mode: "Dark Mode".to_string(),
                        priority_mode: "Priority Mode".to_string(),
                        proxy: "Proxy".to_string(),
                    },
                    advanced: GuiSettingsAdvanced {
                        name: "Advanced".to_string(),
                        warning: "Warning".to_string(),
                        warning_text: "These settings require a restart".to_string(),
                        enable_badges_emotes: "Enable Badges & Emotes".to_string(),
                        available_drops_check: "Available Drops Check".to_string(),
                    },
                    priority_modes: GuiPriorityModes {
                        priority_only: "Priority List Only".to_string(),
                        ending_soonest: "Ending Soonest".to_string(),
                        low_availability: "Low Availability First".to_string(),
                    },
                    game_name: "Game Name".to_string(),
                    priority: "Priority".to_string(),
                    exclude: "Exclude".to_string(),
                    reload: "Reload".to_string(),
                    reload_text: "Reload the application to apply changes".to_string(),
                },
                help: GuiHelp {
                    name: "Help".to_string(),
                    links: GuiHelpLinks {
                        name: "Links".to_string(),
                        inventory: "Inventory".to_string(),
                        campaigns: "Campaigns".to_string(),
                    },
                    how_it_works: "How It Works".to_string(),
                    how_it_works_text: "Every several seconds, the application pretends to watch a particular stream by fetching stream metadata - this is enough to advance the drops. Note that this completely bypasses the need to download any actual stream of video and sound. To keep the status (ONLINE or OFFLINE) of the channels up-to-date, there's a websocket connection established that receives events about streams going up or down, or updates regarding the current number of viewers.".to_string(),
                    getting_started: "Getting Started".to_string(),
                    getting_started_text: "1. Login to the application.\n2. Ensure your Twitch account is linked to all campaigns you're interested in mining.\n3. If you're interested in mining everything possible, change the Priority Mode to anything other than \"Priority list only\" and press on \"Reload\".\n4. If you want to mine specific games first, use the \"Priority\" list to set up an ordered list of games of your choice. Games from the top of the list will be attempted to be mined first, before the ones lower down the list.\n5. Keep the \"Priority mode\" selected as \"Priority list only\", to avoid mining games that are not on the priority list. Or not - it's up to you.\n6. Use the \"Exclude\" list to tell the application which games should never be mined.\n7. Changing the contents of either of the lists, or changing the \"Priority mode\", requires you to press on \"Reload\" for the changes to take an effect.".to_string(),
                    invalidate: GuiInvalidate {
                        button: "Invalidate".to_string(),
                        text: "Invalidate the authentication token (log out):".to_string(),
                    },
                },
            },
        }
    }

    pub fn languages(&self) -> &[String] {
        &self.langs
    }

    pub fn current(&self) -> &str {
        &self.translation.language_name
    }

    pub fn set_language(&mut self, language: &str) -> Result<(), String> {
        if !self.langs.contains(&language.to_string()) {
            return Err("Unrecognized language".to_string());
        } else if self.translation.language_name == language {
            // Same language as currently selected
            return Ok(());
        } else if language == DEFAULT_LANG {
            // Default language selected - use the memory value
            self.translation = Self::default_translation();
        } else {
            // Load from file
            let lang_path = self.lang_path.join(format!("{}.json", language));
            match fs::read_to_string(&lang_path) {
                Ok(content) => {
                    match serde_json::from_str::<Translation>(&content) {
                        Ok(mut translation) => {
                            translation.language_name = language.to_string();
                            self.translation = translation;
                        }
                        Err(e) => {
                            warn!("Failed to parse translation file: {}", e);
                            return Err(format!("Failed to parse translation file: {}", e));
                        }
                    }
                }
                Err(e) => {
                    warn!("Failed to read translation file: {}", e);
                    return Err(format!("Failed to read translation file: {}", e));
                }
            }
        }
        
        self.translation.language_name = language.to_string();
        info!("Switched to language: {}", language);
        Ok(())
    }

    pub fn get(&self, path: &[&str]) -> Result<String, String> {
        if path.is_empty() {
            return Err("Language path expected".to_string());
        }

        // Convert the translation struct to JSON for path navigation
        let json = serde_json::to_value(&self.translation)
            .map_err(|e| format!("Failed to serialize translation: {}", e))?;

        // Navigate the path
        let mut current = &json;
        for key in path {
            current = current
                .get(key)
                .ok_or_else(|| format!("Translation path not found: {:?}", path))?;
        }

        // Extract string value
        current
            .as_str()
            .map(|s| s.to_string())
            .ok_or_else(|| format!("Translation value is not a string: {:?}", path))
    }
}
