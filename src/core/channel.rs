use anyhow::Result;
use base64::{engine::general_purpose, Engine as _};
use flate2::write::GzEncoder;
use flate2::Compression;
use parking_lot::RwLock;
use std::collections::HashMap;
use std::sync::Arc;
use tracing::{debug, warn};

use crate::constants::{GQLPersistedQuery, gql_queries};
use crate::utils::{Game, isonow, json_minify};

/// Represents a live stream
pub struct Stream {
    pub channel: Arc<RwLock<Channel>>,
    pub broadcast_id: i64,
    pub viewers: i64,
    pub drops_enabled: bool,
    pub game: Option<Game>,
    pub title: String,
    pub stream_url: Option<String>,
}

/// Represents drop progress tracking for a specific drop
#[derive(Debug, Clone)]
pub struct DropProgress {
    pub drop_id: String,
    pub channel_id: i64,
    pub current_minutes: i64,
    pub required_minutes: i64,
    pub last_updated: std::time::SystemTime,
}

impl DropProgress {
    pub fn new(drop_id: String, channel_id: i64, current_minutes: i64, required_minutes: i64) -> Self {
        Self {
            drop_id,
            channel_id,
            current_minutes,
            required_minutes,
            last_updated: std::time::SystemTime::now(),
        }
    }
    
    pub fn is_complete(&self) -> bool {
        self.current_minutes >= self.required_minutes
    }
    
    pub fn progress_percent(&self) -> f64 {
        if self.required_minutes == 0 {
            return 100.0;
        }
        (self.current_minutes as f64 / self.required_minutes as f64) * 100.0
    }
}

impl Stream {
    pub fn new(
        channel: Arc<RwLock<Channel>>,
        id: i64,
        game: Option<Game>,
        viewers: i64,
        title: String,
        drops_enabled: bool,
    ) -> Self {
        Self {
            channel,
            broadcast_id: id,
            viewers,
            drops_enabled,
            game,
            title,
            stream_url: None,
        }
    }

    pub fn from_get_stream(channel: Arc<RwLock<Channel>>, channel_data: &serde_json::Value) -> Result<Self> {
        let stream = channel_data.get("stream").ok_or_else(|| anyhow::anyhow!("Missing 'stream' field"))?;
        let settings = channel_data.get("broadcastSettings").ok_or_else(|| anyhow::anyhow!("Missing 'broadcastSettings' field"))?;

        let id = stream.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
        let viewers = stream.get("viewersCount").and_then(|v| v.as_i64()).unwrap_or(0);
        let title = stream.get("title").and_then(|v| v.as_str()).unwrap_or("").to_string();
        
        let game = settings.get("game").and_then(Game::from_json);

        Ok(Self::new(
            channel,
            id,
            game,
            viewers,
            title,
            true, // TODO: check settings.available_drops_check when settings module is ported
        ))
    }

    pub fn from_directory(
        channel: Arc<RwLock<Channel>>,
        channel_data: &serde_json::Value,
        drops_enabled: bool,
    ) -> Result<Self> {
        let id = channel_data.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
        let viewers = channel_data.get("viewersCount").and_then(|v| v.as_i64()).unwrap_or(0);
        let title = channel_data.get("title").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let game = channel_data.get("game").and_then(Game::from_json);

        let mut stream = Self::new(channel, id, game, viewers, title, drops_enabled);
        stream.drops_enabled = drops_enabled;
        Ok(stream)
    }

    pub async fn watch_payload(&self, user_id: i64) -> serde_json::Value {
        let channel = self.channel.read();
        let login = channel.login.clone();
        let channel_id = channel.id;
        let game = self.game.as_ref().map(|g| g.name.clone()).unwrap_or_default();
        let game_id = self.game.as_ref().map(|g| g.id.to_string()).unwrap_or_default();

        serde_json::json!([{
            "event": "minute-watched",
            "properties": {
                "broadcast_id": self.broadcast_id.to_string(),
                "channel_id": channel_id.to_string(),
                "channel": login,
                "client_time": isonow(),
                "game": game,
                "game_id": game_id,
                "hidden": false,
                "is_live": true,
                "live": true,
                "logged_in": true,
                "minutes_logged": 1,
                "muted": false,
                "user_id": user_id.to_string(),
            }
        }])
    }

    pub async fn spade_payload(&self, user_id: i64) -> Result<serde_json::Value> {
        let payload = self.watch_payload(user_id).await;
        let json_str = json_minify(&payload);
        let encoded = general_purpose::STANDARD.encode(json_str.as_bytes());
        
        Ok(serde_json::json!({
            "data": encoded
        }))
    }

    pub async fn gql_payload(&self, user_id: i64) -> Result<GQLPersistedQuery> {
        let payload = self.watch_payload(user_id).await;
        let json_str = json_minify(&payload);
        
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        std::io::Write::write_all(&mut encoder, json_str.as_bytes())?;
        let compressed = encoder.finish()?;
        
        let encoded = general_purpose::STANDARD.encode(&compressed);

        // SendSpadeEvents uses a raw GQL query string, not a persisted query
        Ok(GQLPersistedQuery::new(
            "SendEvents",
            "" // No sha256 hash for raw queries
        ).with_variables(serde_json::json!({
            "input": {
                "events": [encoded]
            }
        })))
    }

    pub async fn get_stream_url(&mut self) -> Result<Option<String>> {
        if let Some(ref url) = self.stream_url {
            return Ok(Some(url.clone()));
        }

        // Get playback access token from GQL
        let queries = gql_queries();
        let persisted = queries.get("PlaybackAccessToken")
            .ok_or_else(|| anyhow::anyhow!("PlaybackAccessToken query not found"))?;
        
        let login = self.channel.read().login.clone();
        
        let op = crate::core::twitch::GQLOperation::new(
            &persisted.operation_name,
            "" // For persisted queries, the query field is empty
        )
        .with_query_hash(&persisted.sha256)
        .with_variables(serde_json::json!({
            "login": login,
            "isVod": false,
            "vodID": ""
        }));

        let twitch = Arc::clone(&self.channel.read().twitch);
        let mut twitch = twitch.lock().await;
        let response = twitch.gql_request(vec![op]).await?;
        drop(twitch);
        let token_data = response
            .get("data")
            .and_then(|d| d.get("streamPlaybackAccessToken"))
            .ok_or_else(|| anyhow::anyhow!("Missing streamPlaybackAccessToken"))?;

        let token_value = token_data.get("value").and_then(|v| v.as_str()).unwrap_or("");
        let token_signature = token_data.get("signature").and_then(|v| v.as_str()).unwrap_or("");

        // Query for available stream qualities
        let url = format!(
            "https://usher.ttvnw.net/api/channel/hls/{}.m3u8?sig={}&token={}",
            login, token_signature, token_value
        );

        // Make a raw HTTP request to get the m3u8 response
        let twitch = Arc::clone(&self.channel.read().twitch);
        let mut twitch = twitch.lock().await;
        let session = twitch.get_session().await?;
        let qualities_response = session
            .get(&url)
            .send()
            .await?;
        drop(twitch);

        let available_qualities = qualities_response.text().await?;

        // Try to parse as JSON
        match serde_json::from_str::<serde_json::Value>(&available_qualities) {
            Ok(json) => {
                let json = if json.is_array() {
                    json.get(0).cloned().unwrap_or(json)
                } else {
                    json
                };

                if let Some(error) = json.get("error").and_then(|v| v.as_str()) {
                    warn!("Stream URL get error: {}", error);
                    self.channel.write().set_offline();
                    return Ok(None);
                }
            }
            Err(_) => {
                // Not JSON, continue with the response
            }
        }

        // Pick the last URL (usually lowest quality)
        let url = available_qualities
            .trim()
            .lines()
            .last()
            .map(|s| s.to_string());

        self.stream_url = url.clone();
        Ok(url)
    }
}

/// Represents a Twitch channel
pub struct Channel {
    pub twitch: Arc<tokio::sync::Mutex<crate::core::twitch::TwitchClient>>,
    pub id: i64,
    pub login: String,
    pub display_name: Option<String>,
    pub spade_url: Option<String>,
    pub stream: Option<Arc<RwLock<Stream>>>,
    pub pending_stream_up: Option<tokio::task::JoinHandle<()>>,
    pub acl_based: bool,
}

impl Channel {
    pub fn new(
        twitch: Arc<tokio::sync::Mutex<crate::core::twitch::TwitchClient>>,
        id: i64,
        login: String,
        display_name: Option<String>,
        acl_based: bool,
    ) -> Self {
        Self {
            twitch,
            id,
            login,
            display_name,
            spade_url: None,
            stream: None,
            pending_stream_up: None,
            acl_based,
        }
    }

    pub fn from_acl(twitch: Arc<tokio::sync::Mutex<crate::core::twitch::TwitchClient>>, data: &serde_json::Value) -> Result<Self> {
        let id = data.get("id").and_then(|v| v.as_i64()).or_else(|| data.get("id").and_then(|v| v.as_str()).and_then(|s| s.parse::<i64>().ok())).unwrap_or(0);
        let login = data.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let display_name = data.get("displayName").and_then(|v| v.as_str()).map(|s| s.to_string());

        Ok(Self::new(twitch, id, login, display_name, true))
    }

    pub fn from_directory(
        twitch: Arc<tokio::sync::Mutex<crate::core::twitch::TwitchClient>>,
        data: &serde_json::Value,
        drops_enabled: bool,
    ) -> Result<Self> {
        let broadcaster = data.get("broadcaster").ok_or_else(|| anyhow::anyhow!("Missing 'broadcaster' field"))?;
        
        let id = broadcaster.get("id").and_then(|v| v.as_i64()).or_else(|| broadcaster.get("id").and_then(|v| v.as_str()).and_then(|s| s.parse::<i64>().ok())).unwrap_or(0);
        let login = broadcaster.get("login").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let display_name = broadcaster.get("displayName").and_then(|v| v.as_str()).map(|s| s.to_string());

        let channel = Arc::new(RwLock::new(Self::new(twitch, id, login, display_name, false)));
        let stream = Stream::from_directory(
            Arc::clone(&channel),
            data,
            drops_enabled,
        )?;
        
        let mut channel = channel.write();
        channel.stream = Some(Arc::new(RwLock::new(stream)));
        
        Ok(Channel {
            twitch: Arc::clone(&channel.twitch),
            id: channel.id,
            login: channel.login.clone(),
            display_name: channel.display_name.clone(),
            spade_url: channel.spade_url.clone(),
            stream: channel.stream.clone(),
            pending_stream_up: channel.pending_stream_up.take(),
            acl_based: channel.acl_based,
        })
    }

    pub fn name(&self) -> &str {
        self.display_name.as_deref().unwrap_or(&self.login)
    }

    // NOTE: This blocking_lock() is safe only if called from a non-async context.
    // Currently dead code (no callers). If called from the async state machine,
    // convert to async and .await the lock.
    pub fn url(&self) -> String {
        format!("{}/{}", self.twitch.blocking_lock().client_type.client_url, self.login)
    }

    pub fn online(&self) -> bool {
        self.stream.is_some()
    }

    pub fn offline(&self) -> bool {
        self.stream.is_none() && self.pending_stream_up.is_none()
    }

    pub fn pending_online(&self) -> bool {
        self.stream.is_none() && self.pending_stream_up.is_some()
    }

    pub fn game(&self) -> Option<Game> {
        self.stream.as_ref().and_then(|s| s.read().game.clone())
    }

    pub fn viewers(&self) -> Option<i64> {
        self.stream.as_ref().map(|s| s.read().viewers)
    }

    pub fn set_viewers(&self, value: i64) {
        if let Some(ref stream) = self.stream {
            stream.write().viewers = value;
        }
    }

    pub fn drops_enabled(&self) -> bool {
        self.stream.as_ref().map(|s| s.read().drops_enabled).unwrap_or(false)
    }

    pub fn set_stream(&mut self, stream: Stream) {
        self.stream = Some(Arc::new(RwLock::new(stream)));
    }

    pub fn set_offline(&mut self) {
        if let Some(handle) = self.pending_stream_up.take() {
            handle.abort();
        }
        self.stream = None;
    }

    pub fn set_online(&mut self, stream: Stream) {
        if let Some(handle) = self.pending_stream_up.take() {
            handle.abort();
        }
        self.stream = Some(Arc::new(RwLock::new(stream)));
    }

    pub fn remove(self) {
        // Cancel pending stream_up task if it exists
        // In Python, this also removes from GUI, but we don't have GUI yet
        if let Some(handle) = self.pending_stream_up {
            handle.abort();
        }
    }

    /// Spawn a delayed task to verify the stream is actually online after ONLINE_DELAY_SECONDS.
    /// Mirrors Python's check_online at reference_app/channel.py:395-410.
    pub fn check_online(&mut self) {
        if self.pending_stream_up.is_some() {
            return;
        }
        
        let channel_arc = Arc::new(tokio::sync::Mutex::new(Channel {
            twitch: Arc::clone(&self.twitch),
            id: self.id,
            login: self.login.clone(),
            display_name: self.display_name.clone(),
            spade_url: self.spade_url.clone(),
            stream: self.stream.clone(),
            pending_stream_up: None,
            acl_based: self.acl_based,
        }));
        
        let handle = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(crate::constants::ONLINE_DELAY_SECONDS)).await;
            
            let mut channel = channel_arc.lock().await;
            channel.pending_stream_up = None;
            
            // Call update_stream to verify the stream is actually online
            // Note: In Python, this is an async method that fetches stream data via GQL.
            // For now, we just log that the delay has elapsed.
            debug!("ONLINE_DELAY elapsed for channel {}", channel.login);
        });
        
        self.pending_stream_up = Some(handle);
    }

    pub fn stream_gql(&self) -> crate::core::twitch::GQLOperation {
        let query = &crate::constants::gql_queries()["GetStreamInfo"];
        crate::core::twitch::GQLOperation::new(&query.operation_name, "")
            .with_query_hash(&query.sha256)
            .with_variables(serde_json::json!({
                "channel": self.login
            }))
    }

    pub fn external_update(&mut self, channel_data: &serde_json::Value, available_drops: &[serde_json::Value]) {
        if channel_data.get("stream").is_none() {
            self.stream = None;
            return;
        }
        
        let channel_arc = Arc::new(RwLock::new(Channel {
            twitch: Arc::clone(&self.twitch),
            id: self.id,
            login: self.login.clone(),
            display_name: self.display_name.clone(),
            spade_url: self.spade_url.clone(),
            stream: None,
            pending_stream_up: self.pending_stream_up.take(),
            acl_based: self.acl_based,
        }));
        
        match Stream::from_get_stream(Arc::clone(&channel_arc), channel_data) {
            Ok(mut stream) => {
                if !stream.drops_enabled {
                    stream.drops_enabled = Self::check_drops_enabled(self, available_drops);
                }
                self.stream = Some(Arc::new(RwLock::new(stream)));
            }
            Err(e) => {
                debug!("Failed to create stream from external update for {}: {}", self.login, e);
            }
        }
    }

    fn check_drops_enabled(
        channel: &Channel,
        available_drops: &[serde_json::Value],
    ) -> bool {
        // Python: channel.py:326-333
        // Check if any campaign can earn for this channel (ignore_channel_status=True)
        // Note: We can't await here, so we'll use a blocking approach
        // This is called from bulk_check_online which already has the lock
        available_drops.iter().any(|drop_data| {
            if let Some(campaign_id) = drop_data.get("id").and_then(|v| v.as_str()) {
                if let Some(campaign) = channel.twitch.blocking_lock().campaigns.get(campaign_id) {
                    return campaign.can_earn_channel(channel, true);
                }
            }
            false
        })
    }
    
    /// Get the best channel to watch based on drop progress and settings
    /// Returns channel ID and a priority score (higher = better to watch)
    pub async fn get_watch_priority(
        channel_id: i64,
        channel: &Arc<tokio::sync::Mutex<Channel>>,
        drop_progress: &HashMap<String, DropProgress>,
        exclude_list: &std::collections::HashSet<String>,
        priority_list: &[String],
        priority_mode: crate::constants::PriorityMode,
    ) -> Option<(i64, f64)> {
        let channel = channel.lock().await;
        
        // Skip offline channels
        if !channel.online() {
            return None;
        }
        
        // Skip channels without drops enabled
        if !channel.drops_enabled() {
            return None;
        }
        
        // Check exclude list
        let channel_name = channel.name().to_lowercase();
        if exclude_list.contains(&channel_name) {
            debug!("Skipping excluded channel: {}", channel_name);
            return None;
        }
        
        // Check priority list
        let is_priority = priority_list.iter().any(|p| p.to_lowercase() == channel_name);
        
        // In PriorityOnly mode, skip non-priority channels
        if matches!(priority_mode, crate::constants::PriorityMode::PriorityOnly) && !is_priority {
            debug!("Skipping non-priority channel in PriorityOnly mode: {}", channel_name);
            return None;
        }
        
        // Calculate priority based on drop progress
        let mut best_score = 0.0f64;
        let mut has_progress = false;
        
        for progress in drop_progress.values() {
            if progress.channel_id == channel_id && !progress.is_complete() {
                has_progress = true;
                // Higher score for drops closer to completion
                let score = progress.progress_percent();
                best_score = best_score.max(score);
            }
        }
        
        // If no active drops, use viewer count as fallback
        if !has_progress {
            if let Some(viewers) = channel.viewers() {
                best_score = (viewers as f64).sqrt(); // Square root to dampen huge viewer counts
            }
        }
        
        // Boost priority channels in EndingSoonest and LowAvblFirst modes
        if is_priority && !matches!(priority_mode, crate::constants::PriorityMode::PriorityOnly) {
            match priority_mode {
                crate::constants::PriorityMode::EndingSoonest => {
                    // Boost channels with drops closer to completion
                    best_score *= 1.5;
                }
                crate::constants::PriorityMode::LowAvblFirst => {
                    // Boost priority channels (they likely have drops available)
                    best_score *= 1.2;
                }
                _ => {}
            }
        }
        
        Some((channel_id, best_score))
    }
}

impl Clone for Channel {
    fn clone(&self) -> Self {
        Self {
            twitch: Arc::clone(&self.twitch),
            id: self.id,
            login: self.login.clone(),
            display_name: self.display_name.clone(),
            spade_url: self.spade_url.clone(),
            stream: self.stream.clone(),
            pending_stream_up: None,
            acl_based: self.acl_based,
        }
    }
}