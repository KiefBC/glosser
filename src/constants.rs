use std::collections::HashMap;

/// Maximum integer value
pub const MAX_INT: i64 = i64::MAX;

/// Maximum extra minutes for drop progress
pub const MAX_EXTRA_MINUTES: u32 = 15;

/// Base topics (always present)
pub const BASE_TOPICS: usize = 2;

/// Maximum number of websocket connections
pub const MAX_WEBSOCKETS: usize = 8;

/// WebSocket topics limit per connection
pub const WS_TOPICS_LIMIT: usize = 50;

/// Topics per channel
pub const TOPICS_PER_CHANNEL: usize = 2;

/// Maximum topics across all websockets
pub const MAX_TOPICS: usize = (MAX_WEBSOCKETS * WS_TOPICS_LIMIT) - BASE_TOPICS;

/// Maximum channels that can be tracked
pub const MAX_CHANNELS: usize = MAX_TOPICS / TOPICS_PER_CHANNEL;

/// Default language
pub const DEFAULT_LANG: &str = "English";

/// Ping interval in minutes
pub const PING_INTERVAL_MINUTES: u64 = 3;

/// Ping timeout in seconds
pub const PING_TIMEOUT_SECONDS: u64 = 10;

/// Delay before considering a channel online
pub const ONLINE_DELAY_SECONDS: u64 = 120;

/// Watch interval in seconds
pub const WATCH_INTERVAL_SECONDS: u64 = 20;

/// Threshold (in seconds remaining within the current minute) below which the
/// watch loop treats the minute as "almost done" and proactively queries GQL or
/// bumps minutes, because Twitch may have temporarily stopped reporting drop
/// progress. Mirrors Python's `CampaignProgress.ALMOST_DONE_SECONDS`
/// (reference_app/gui.py:638).
pub const ALMOST_DONE_SECONDS: u64 = 10;

/// Whether the application is packaged (e.g., in an AppImage or executable)
#[cfg(debug_assertions)]
pub const IS_PACKAGED: bool = false;

#[cfg(not(debug_assertions))]
pub const IS_PACKAGED: bool = true;

/// Application state
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    Idle,
    InventoryFetch,
    GamesUpdate,
    ChannelsFetch,
    ChannelsCleanup,
    ChannelSwitch,
    Restart,
    Exit,
}

/// Priority mode for mining
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum PriorityMode {
    PriorityOnly = 0,
    EndingSoonest = 1,
    LowAvblFirst = 2,
}

/// Client information for Twitch API
#[derive(Debug, Clone)]
pub struct ClientInfo {
    pub client_url: String,
    pub client_id: String,
    pub user_agent: String,
}

impl ClientInfo {
    pub fn new(client_url: &str, client_id: &str, user_agents: &[&str]) -> Self {
        use rand::seq::SliceRandom;
        let user_agent = if user_agents.len() == 1 {
            user_agents[0].to_string()
        } else {
            let mut rng = rand::thread_rng();
            user_agents.choose(&mut rng).unwrap().to_string()
        };
        
        Self {
            client_url: client_url.to_string(),
            client_id: client_id.to_string(),
            user_agent,
        }
    }
}

/// Predefined client types
pub mod client_type {
    use super::ClientInfo;

    pub fn web() -> ClientInfo {
        ClientInfo::new(
            "https://www.twitch.tv",
            "kimne78kx3ncx6brgo4mv6wki5h1ko",
            &[
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
                 (KHTML, like Gecko) Chrome/156.0.0.0 Safari/537.36",
            ],
        )
    }

    pub fn mobile_web() -> ClientInfo {
        ClientInfo::new(
            "https://m.twitch.tv",
            "r8s4dac0uhzifbpu9sjdiwzctle17ff",
            &[
                "Mozilla/5.0 (Linux; Android 16) AppleWebKit/537.36 \
                 (KHTML, like Gecko) Chrome/156.0.8078.54 Mobile Safari/537.36",
                "Mozilla/5.0 (Linux; Android 16; SM-A205U) AppleWebKit/537.36 \
                 (KHTML, like Gecko) Chrome/156.0.8078.54 Mobile Safari/537.36",
                "Mozilla/5.0 (Linux; Android 16; SM-A102U) AppleWebKit/537.36 \
                 (KHTML, like Gecko) Chrome/156.0.8078.54 Mobile Safari/537.36",
                "Mozilla/5.0 (Linux; Android 16; SM-G960U) AppleWebKit/537.36 \
                 (KHTML, like Gecko) Chrome/156.0.8078.54 Mobile Safari/537.36",
                "Mozilla/5.0 (Linux; Android 16; SM-N960U) AppleWebKit/537.36 \
                 (KHTML, like Gecko) Chrome/156.0.8078.54 Mobile Safari/537.36",
                "Mozilla/5.0 (Linux; Android 16; LM-Q720) AppleWebKit/537.36 \
                 (KHTML, like Gecko) Chrome/156.0.8078.54 Mobile Safari/537.36",
                "Mozilla/5.0 (Linux; Android 16; LM-X420) AppleWebKit/537.36 \
                 (KHTML, like Gecko) Chrome/156.0.8078.54 Mobile Safari/537.36",
            ],
        )
    }

    pub fn android_app() -> ClientInfo {
        ClientInfo::new(
            "https://www.twitch.tv",
            "kd1unb4b3q4t58fwlpcbzcbnm76a8fp",
            &[
                "Dalvik/2.1.0 (Linux; U; Android 16; SM-S911B Build/TP1A.220624.014) \
                 tv.twitch.android.app/31.8.0/3108006",
                "Dalvik/2.1.0 (Linux; U; Android 16; SM-S938B Build/BP2A.250605.031) \
                 tv.twitch.android.app/31.8.0/3108006",
                "Dalvik/2.1.0 (Linux; Android 16; SM-X716N Build/UP1A.231005.007) \
                 tv.twitch.android.app/31.8.0/3108006",
                "Dalvik/2.1.0 (Linux; U; Android 15; SM-G990B Build/AP3A.240905.015.A2) \
                 tv.twitch.android.app/31.8.0/3108006",
                "Dalvik/2.1.0 (Linux; U; Android 15; SM-G970F Build/AP3A.241105.008) \
                 tv.twitch.android.app/31.8.0/3108006",
                "Dalvik/2.1.0 (Linux; U; Android 15; SM-A566E Build/AP3A.240905.015.A2) \
                 tv.twitch.android.app/31.8.0/3108006",
                "Dalvik/2.1.0 (Linux; U; Android 14; SM-X306B Build/UP1A.231005.007) \
                 tv.twitch.android.app/31.8.0/3108006",
            ],
        )
    }

    pub fn smartbox() -> ClientInfo {
        ClientInfo::new(
            "https://android.tv.twitch.tv",
            "ue6666qo983tsx6so1t0vnawi233wa",
            &[
                "Mozilla/5.0 (Linux; Android 7.1; Smart Box C1) AppleWebKit/537.36 \
                 (KHTML, like Gecko) Chrome/156.0.0.0 Safari/537.36",
            ],
        )
    }
}

/// Recursively merge `overlay` into `base` in place, mirroring Python's
/// `_merge_vars`: nested objects merge recursively, scalars overwrite.
fn deep_merge_vars(base: &mut serde_json::Value, overlay: &serde_json::Value) {
    let (Some(base_obj), Some(overlay_obj)) = (base.as_object_mut(), overlay.as_object()) else {
        *base = overlay.clone();
        return;
    };
    for (k, v) in overlay_obj {
        match base_obj.get_mut(k) {
            Some(existing) if existing.is_object() && v.is_object() => {
                deep_merge_vars(existing, v);
            }
            _ => {
                base_obj.insert(k.clone(), v.clone());
            }
        }
    }
}

/// Public wrapper around [`deep_merge_vars`] for use by other modules.
pub fn deep_merge_vars_pub(base: &mut serde_json::Value, overlay: &serde_json::Value) {
    deep_merge_vars(base, overlay);
}

/// GQL query definition carrying a raw query string, mirroring Python's
/// `GQLQuery` (reference_app/constants.py:269-280).
///
/// Unlike [`GQLPersistedQuery`] this has no persisted-query hash: the whole
/// operation is sent inline, and the payload is passed gzip-compressed and
/// base64-encoded under `input.data`.
#[derive(Debug, Clone)]
pub struct GQLQuery {
    pub query: String,
    pub variables: serde_json::Value,
}

impl GQLQuery {
    /// Build a raw query from the mutation text and its gzip+base64 payload.
    ///
    /// The variable shape is fixed: `{"input": {"data", "repository",
    /// "encoding"}}`, matching Python's `GQLQuery.__init__`
    /// (reference_app/constants.py:271-279).
    pub fn new(query: &str, g64data: &str) -> Self {
        Self {
            query: query.to_string(),
            variables: serde_json::json!({
                "input": {
                    "data": g64data,
                    "repository": "twilight",
                    "encoding": "GZIP_B64"
                }
            }),
        }
    }
}

/// GQL persisted query definition
#[derive(Debug, Clone)]
pub struct GQLPersistedQuery {
    pub operation_name: String,
    pub sha256: String,
    pub variables: Option<serde_json::Value>,
}

impl GQLPersistedQuery {
    pub fn new(name: &str, sha256: &str) -> Self {
        Self {
            operation_name: name.to_string(),
            sha256: sha256.to_string(),
            variables: None,
        }
    }

    pub fn with_variables(mut self, variables: serde_json::Value) -> Self {
        // Deep-merge into the existing base variables, mirroring Python's
        // _merge_vars: nested objects are merged recursively, scalars overwrite.
        match self.variables.take() {
            Some(mut base) => {
                deep_merge_vars(&mut base, &variables);
                self.variables = Some(base);
            }
            None => self.variables = Some(variables),
        }
        self
    }

    pub fn to_json(&self) -> serde_json::Value {
        let mut obj = serde_json::json!({
            "operationName": self.operation_name,
            "extensions": {
                "persistedQuery": {
                    "version": 1,
                    "sha256Hash": self.sha256
                }
            }
        });

        if let Some(vars) = &self.variables {
            obj["variables"] = vars.clone();
        }

        obj
    }
}

/// All GQL queries used by the application
pub fn gql_queries() -> HashMap<&'static str, GQLPersistedQuery> {
    let mut queries = HashMap::new();

    queries.insert(
        "GetStreamInfo",
        GQLPersistedQuery::new(
            "VideoPlayerStreamInfoOverlayChannel",
            "198492e0857f6aedead9665c81c5a06d67b25b58034649687124083ff288597d",
        )
        .with_variables(serde_json::json!({
            "channel": null  // channel login - to be filled
        })),
    );

    queries.insert(
        "ClaimCommunityPoints",
        GQLPersistedQuery::new(
            "ClaimCommunityPoints",
            "46aaeebe02c99afdf4fc97c7c0cba964124bf6b0af229395f1f6d1feed05b3d0",
        )
        .with_variables(serde_json::json!({
            "input": {
                "claimID": null,
                "channelID": null
            }
        })),
    );

    queries.insert(
        "ClaimDrop",
        GQLPersistedQuery::new(
            "DropsPage_ClaimDropRewards",
            "a455deea71bdc9015b78eb49f4acfbce8baa7ccbedd28e549bb025bd0f751930",
        )
        .with_variables(serde_json::json!({
            "input": {
                "dropInstanceID": null
            }
        })),
    );

    queries.insert(
        "ChannelPointsContext",
        GQLPersistedQuery::new(
            "ChannelPointsContext",
            "374314de591e69925fce3ddc2bcf085796f56ebb8cad67a0daa3165c03adc345",
        )
        .with_variables(serde_json::json!({
            "channelLogin": null
        })),
    );

    queries.insert(
        "Inventory",
        GQLPersistedQuery::new(
            "Inventory",
            "8337eb8541b314040b0edde0c09c5c7a2783ba1960aa9edfbf3bac16d0fec404",
        )
        .with_variables(serde_json::json!({
            "fetchRewardCampaigns": false
        })),
    );

    queries.insert(
        "CurrentDrop",
        GQLPersistedQuery::new(
            "DropCurrentSessionContext",
            "4d06b702d25d652afb9ef835d2a550031f1cf762b193523a92166f40ea3d142b",
        )
        .with_variables(serde_json::json!({
            "channelID": null,
            "channelLogin": ""
        })),
    );

    queries.insert(
        "Campaigns",
        GQLPersistedQuery::new(
            "ViewerDropsDashboard",
            "c16bb890cc8ce7647a96ee69cd313d423a378a3dedadf630a1017cde18975feb",
        )
        .with_variables(serde_json::json!({
            "fetchRewardCampaigns": false
        })),
    );

    queries.insert(
        "CampaignDetails",
        GQLPersistedQuery::new(
            "DropCampaignDetails",
            "039277bf98f3130929262cc7c6efd9c141ca3749cb6dca442fc8ead9a53f77c1",
        )
        .with_variables(serde_json::json!({
            "channelLogin": null,
            "dropID": null
        })),
    );

    queries.insert(
        "AvailableDrops",
        GQLPersistedQuery::new(
            "DropsHighlightService_AvailableDrops",
            "782dad0f032942260171d2d80a654f88bdd0c5a9dddc392e9bc92218a0f42d20",
        )
        .with_variables(serde_json::json!({
            "channelID": null
        })),
    );

    queries.insert(
        "PlaybackAccessToken",
        GQLPersistedQuery::new(
            "PlaybackAccessToken",
            "ed230aa1e33e07eebb8928504583da78a5173989fadfb1ac94be06a04f3cdbe9",
        )
        .with_variables(serde_json::json!({
            "isLive": true,
            "isVod": false,
            "login": null,
            "platform": "web",
            "playerType": "site",
            "vodID": ""
        })),
    );

    queries.insert(
        "GameDirectory",
        GQLPersistedQuery::new(
            "DirectoryPage_Game",
            "86bcceb4e8b1a51256ff8eed8bd8aae4acacf80d737efe904f84f3aeadf8cafd",
        )
        .with_variables(serde_json::json!({
            "limit": 30,
            "slug": null,
            "imageWidth": 50,
            "includeCostreaming": false,
            "options": {
                "broadcasterLanguages": [],
                "freeformTags": null,
                "includeRestricted": ["SUB_ONLY_LIVE"],
                "recommendationsContext": {"platform": "web"},
                "sort": "RELEVANCE",
                "systemFilters": [],
                "tags": [],
                "requestID": "JIRA-VXP-2397"
            },
            "sortTypeIsRecency": false
        })),
    );

    queries.insert(
        "SlugRedirect",
        GQLPersistedQuery::new(
            "DirectoryGameRedirect",
            "1f0300090caceec51f33c5e20647aceff9017f740f223c3c532ba6fa59f6b6cc",
        )
        .with_variables(serde_json::json!({
            "name": null
        })),
    );

    queries.insert(
        "NotificationsView",
        GQLPersistedQuery::new(
            "OnsiteNotifications_View",
            "e8e06193f8df73d04a1260df318585d1bd7a7bb447afa058e52095513f2bfa4f",
        )
        .with_variables(serde_json::json!({
            "input": {}
        })),
    );

    queries.insert(
        "NotificationsList",
        GQLPersistedQuery::new(
            "OnsiteNotifications_ListNotifications",
            "11cdb54a2706c2c0b2969769907675680f02a6e77d8afe79a749180ad16bfea6",
        )
        .with_variables(serde_json::json!({
            "cursor": "",
            "displayType": "VIEWER",
            "language": "en",
            "limit": 10,
            "shouldLoadLastBroadcast": false
        })),
    );

    queries.insert(
        "NotificationsDelete",
        GQLPersistedQuery::new(
            "OnsiteNotifications_DeleteNotification",
            "13d463c831f28ffe17dccf55b3148ed8b3edbbd0ebadd56352f1ff0160616816",
        )
        .with_variables(serde_json::json!({
            "input": {
                "id": ""
            }
        })),
    );

    queries
}

/// WebSocket topic categories and names
pub mod websocket_topics {
    use std::collections::HashMap;

    pub fn topics() -> HashMap<&'static str, HashMap<&'static str, &'static str>> {
        let mut topics = HashMap::new();

        let mut user = HashMap::new();
        user.insert("Presence", "presence");
        user.insert("Drops", "user-drop-events");
        user.insert("Notifications", "onsite-notifications");
        user.insert("CommunityPoints", "community-points-user-v1");
        topics.insert("User", user);

        let mut channel = HashMap::new();
        channel.insert("Drops", "channel-drop-events");
        channel.insert("StreamState", "video-playback-by-id");
        channel.insert("StreamUpdate", "broadcast-settings-update");
        channel.insert("CommunityPoints", "community-points-channel-v1");
        topics.insert("Channel", channel);

        topics
    }
}