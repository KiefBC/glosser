use anyhow::Result;
use base64::{engine::general_purpose, Engine as _};
use flate2::write::GzEncoder;
use flate2::Compression;
use parking_lot::RwLock;
use std::collections::HashMap;
use std::sync::Arc;
use tracing::{debug, error, warn};

use crate::constants::{GQLQuery, gql_queries};
use crate::core::twitch::{GQLOperation, TwitchClient};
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

    /// Build a `Stream` from a GetStreamInfo user object.
    ///
    /// `available_drops_check` is read by the caller and passed in rather than
    /// fetched via `blocking_lock()`: the async callers already hold the client
    /// mutex, and `bulk_check_online` holds it through `&mut self`.
    pub fn from_get_stream(
        channel: Arc<RwLock<Channel>>,
        channel_data: &serde_json::Value,
        available_drops_check: bool,
    ) -> Result<Self> {
        let stream = channel_data.get("stream").ok_or_else(|| anyhow::anyhow!("Missing 'stream' field"))?;
        let settings = channel_data.get("broadcastSettings").ok_or_else(|| anyhow::anyhow!("Missing 'broadcastSettings' field"))?;

        let id = stream.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
        let viewers = stream.get("viewersCount").and_then(|v| v.as_i64()).unwrap_or(0);
        // Python reads the title off broadcastSettings (reference_app/channel.py:92)
        let title = settings
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        let game = settings.get("game").and_then(Game::from_json);

        Ok(Self::new(
            channel,
            id,
            game,
            viewers,
            title,
            !available_drops_check,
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

    pub fn watch_payload(&self, user_id: i64) -> serde_json::Value {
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
                // Python sends the raw int, not a string
                // (reference_app/channel.py:60).
                "user_id": user_id,
            }
        }])
    }

    pub fn spade_payload(&self, user_id: i64) -> Result<serde_json::Value> {
        let payload = self.watch_payload(user_id);
        let json_str = json_minify(&payload);
        let encoded = general_purpose::STANDARD.encode(json_str.as_bytes());
        
        Ok(serde_json::json!({
            "data": encoded
        }))
    }

    /// Build the SendEvents payload sent to advance drop progress.
    ///
    /// Mirrors Python's `Stream.gql_payload` (reference_app/channel.py:75-85):
    /// a raw mutation string carrying the gzip+base64 encoded minute-watched
    /// event list, not a persisted query.
    pub fn gql_payload(&self, user_id: i64) -> Result<GQLQuery> {
        let payload = self.watch_payload(user_id);
        let json_str = json_minify(&payload);

        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        std::io::Write::write_all(&mut encoder, json_str.as_bytes())?;
        let compressed = encoder.finish()?;

        let encoded = general_purpose::STANDARD.encode(&compressed);

        // NOTE: this mutation string is verbatim from Python
        // (reference_app/channel.py:78-81), including its newlines and spacing.
        Ok(GQLQuery::new(
            "\n mutation SendEvents($input: SendSpadeEventsInput!) \
             {\n sendSpadeEvents(input: $input) {\n statusCode\n}\n}\n",
            &encoded,
        ))
    }

    pub async fn get_stream_url(&mut self) -> Result<Option<String>> {
        if let Some(ref url) = self.stream_url {
            return Ok(Some(url.clone()));
        }

        let url = Self::resolve_stream_url(&self.channel).await?;
        self.stream_url = url.clone();
        Ok(url)
    }

    async fn resolve_stream_url(channel: &Arc<RwLock<Channel>>) -> Result<Option<String>> {
        // Get playback access token from GQL
        let queries = gql_queries();
        let persisted = queries.get("PlaybackAccessToken")
            .ok_or_else(|| anyhow::anyhow!("PlaybackAccessToken query not found"))?;
        
        let (login, twitch) = {
            let channel = channel.read();
            (channel.login.clone(), Arc::clone(&channel.twitch))
        };

        // NOTE: go through `from_persisted` rather than building the operation
        // by hand. Python passes only `{"login": ...}` to `with_variables`
        // (reference_app/channel.py:123), which deep-merges into the template's
        // base variables (`isLive`, `platform`, `playerType`, ...) — see
        // reference_app/constants.py:391-398. Constructing `GQLOperation`
        // directly would replace those and drop them from the request.
        let op = crate::core::twitch::GQLOperation::from_persisted(persisted)
            .with_variables(serde_json::json!({"login": login}));

        let response = TwitchClient::shared_gql_request(&twitch, vec![op]).await?;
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
        let session = twitch.lock().await.get_session().await?.clone();
        let qualities_response = session.get(&url).send().await?;
        let available_qualities = qualities_response.text().await?;

        // Try to parse as JSON. A successful decode means the response was an
        // error object rather than an m3u8 playlist, so bail out either way —
        // see reference_app/channel.py:139-152, where the `else` branch
        // `return None`s whether or not an "error" key is present.
        match serde_json::from_str::<serde_json::Value>(&available_qualities) {
            Ok(json) => {
                let json = if json.is_array() {
                    json.get(0).cloned().unwrap_or(json)
                } else {
                    json
                };

                if let Some(error) = json.get("error").and_then(|v| v.as_str()) {
                    warn!("Stream URL get error: {}", error);
                    channel.write().set_offline();
                }
                return Ok(None);
            }
            Err(_) => {
                // Not JSON: this is the expected path, continue with the response
            }
        }

        // Pick the last URL (usually lowest quality)
        let url = available_qualities
            .trim()
            .lines()
            .last()
            .map(|s| s.to_string());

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

    /// Detach the pending "stream is coming online" task.
    /// Mirrors the cancel in Python's `remove` (reference_app/channel.py:296-300).
    pub fn cancel_pending_stream_up(&mut self) {
        if let Some(handle) = self.pending_stream_up.take() {
            handle.abort();
        }
    }

    /// Set the channel offline and fire `on_channel_update`, mirroring Python's
    /// `set_offline` (reference_app/channel.py:412-430).
    ///
    /// The client Arc is passed in rather than read from `self.twitch` so the
    /// caller can drop the channel lock before we take the (heavier) client lock.
    pub async fn set_offline_with_client(
        &mut self,
        twitch: &Arc<tokio::sync::Mutex<crate::core::twitch::TwitchClient>>,
    ) {
        self.cancel_pending_stream_up();

        let old_stream = self.stream.take();
        let Some(old_stream) = old_stream else {
            return;
        };

        // `on_channel_update` acquires the client lock in short scopes itself,
        // so we must not hold the lock here (non-reentrant mutex deadlock).
        crate::core::twitch::TwitchClient::on_channel_update(
            twitch,
            self,
            Some(old_stream),
            None,
        )
        .await;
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

    /// Spawn a delayed task to verify the stream is actually online after
    /// ONLINE_DELAY_SECONDS. Mirrors Python's check_online
    /// (reference_app/channel.py:405-410).
    ///
    /// The task must operate on the *same* `Arc` that lives in
    /// `TwitchClient::channels`, otherwise the delayed `update_stream` writes
    /// into a throwaway clone and the map never sees the result.
    pub fn check_online(&mut self, twitch: &Arc<tokio::sync::Mutex<crate::core::twitch::TwitchClient>>) {
        if self.pending_stream_up.is_some() {
            return;
        }

        let twitch = Arc::clone(twitch);
        let channel_id = self.id;

        let handle = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(crate::constants::ONLINE_DELAY_SECONDS)).await;

            let Some(channel_arc) = twitch.lock().await.channels.get(&channel_id).cloned() else {
                debug!("Channel {} removed before ONLINE_DELAY elapsed", channel_id);
                return;
            };

            let mut snapshot = channel_arc.lock().await.clone_shallow();
            let result = snapshot.get_stream(&twitch).await;
            let (channel, before) = {
                let mut channel = channel_arc.lock().await;
                if channel.pending_stream_up.take().is_none() {
                    return;
                }
                let stream = match result {
                    Ok(stream) => stream,
                    Err(e) => {
                        warn!("Failed to update stream for {}: {}", channel.login, e);
                        return;
                    }
                };
                let before = channel.stream.take();
                channel.display_name = snapshot.display_name;
                channel.stream = stream.map(|s| Arc::new(RwLock::new(s)));
                (channel.clone(), before)
            };
            TwitchClient::on_channel_update(&twitch, &channel, before, channel.stream.clone()).await;
        });

        self.pending_stream_up = Some(handle);
    }

    /// Simulate watching the stream by requesting its playlist and chunk list.
    ///
    /// Mirrors Python's `Channel.send_watch` (reference_app/channel.py:432-483).
    /// This is the mechanism that actually advances drops: Twitch counts the
    /// playlist/chunk requests as viewer activity, which is why the watch loop
    /// repeats every `WATCH_INTERVAL_SECONDS`.
    ///
    /// Returns `false` on any failure path, matching Python's `bool` return:
    /// no stream, no resolvable URL, a playlist status >= 400, a playlist body
    /// that parses as JSON (an error object), or a chunk HEAD that isn't 200.
    pub async fn send_watch(&mut self) -> bool {
        // Python returns False when there is no stream object at all.
        let Some(stream_arc) = self.stream.clone() else {
            return false;
        };

        let (cached, channel) = {
            let stream = stream_arc.read();
            (stream.stream_url.clone(), Arc::clone(&stream.channel))
        };
        let stream_url = match cached {
            Some(url) => url,
            None => match Stream::resolve_stream_url(&channel).await {
                Ok(Some(url)) => {
                    stream_arc.write().stream_url = Some(url.clone());
                    url
                }
                Ok(None) => return false,
                Err(e) => {
                    debug!("Failed to get stream URL for {}: {}", self.login, e);
                    return false;
                }
            },
        };

        let session = match self.twitch.lock().await.get_session().await {
            Ok(session) => session.clone(),
            Err(e) => {
                debug!("Failed to get session for {}: {}", self.login, e);
                return false;
            }
        };
        let available_chunks = {
            let response = match session
                .get(&stream_url)
                .header(reqwest::header::CONNECTION, "close")
                .send()
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    debug!("Failed to fetch playlist for {}: {}", self.login, e);
                    return false;
                }
            };
            // A status >= 400 here means the stream went offline: asking for a
            // chunk list of a dead stream returns a 404.
            if response.status().as_u16() >= 400 {
                debug!(
                    "Playlist for {} returned {}, stream likely offline",
                    self.login,
                    response.status()
                );
                return false;
            }
            match response.text().await {
                Ok(text) => text,
                Err(e) => {
                    debug!("Failed to read playlist for {}: {}", self.login, e);
                    return false;
                }
            }
        };

        // The response may contain some invalid JSON with duplicate double quotes
        // in the value strings: remove the "url" key entirely to get rid of them.
        // If no JSON can be found within the response, this is a no-op.
        let available_chunks = remove_url_keys(&available_chunks);

        // Try to decode the suspected JSON.
        match serde_json::from_str::<serde_json::Value>(&available_chunks) {
            Ok(decoded) => {
                // JSON was decoded: this is the failure path.
                let decoded = match decoded.as_array() {
                    Some(list) => match list.first() {
                        Some(first) => first.clone(),
                        None => decoded,
                    },
                    None => decoded,
                };
                if let Some(err) = decoded.get("error").and_then(|v| v.as_str()) {
                    error!("Send watch error: \"{}\"", err);
                }
                return false;
            }
            Err(_) => {
                // No JSON: this is the expected path, continue with the below.
            }
        }

        // The list contains roughly 15 chunks of the stream at ~2s intervals. A
        // HEAD request is enough to advance the drops without downloading the
        // actual stream data.
        let chunks: Vec<&str> = available_chunks
            .trim()
            .split('\n')
            .filter(|chunk| chunk.starts_with("http"))
            .collect();

        for chunk_url in chunks {
            let response = match session.head(chunk_url).send().await {
                Ok(r) => r,
                Err(e) => {
                    debug!("Chunk HEAD failed for {}: {}", self.login, e);
                    return false;
                }
            };
            if response.status() != reqwest::StatusCode::OK {
                debug!(
                    "Chunk HEAD for {} returned {}",
                    self.login,
                    response.status()
                );
                return false;
            }
        }

        true
    }

    /// Fetch the channel's current stream from GQL.
    /// Mirrors Python's get_stream (reference_app/channel.py:349-378).
    ///
    /// Returns `Ok(None)` when the channel has no live stream.
    ///
    /// The client Arc is a parameter so callers can drop the channel lock first;
    /// `gql_request` takes `&mut self` on the client.
    pub async fn get_stream(
        &mut self,
        twitch: &Arc<tokio::sync::Mutex<crate::core::twitch::TwitchClient>>,
    ) -> Result<Option<Stream>> {
        let available_drops_check = twitch.lock().await.settings.read().available_drops_check();

        let response = TwitchClient::shared_gql_request(twitch, vec![self.stream_gql()])
            .await
            .map_err(|e| anyhow::anyhow!("Channel: {}: {}", self.login, e))?;

        let channel_data = response
            .pointer("/data/user")
            .filter(|v| !v.is_null());
        let Some(channel_data) = channel_data else {
            return Ok(None);
        };

        if self.display_name.is_none() {
            if let Some(name) = channel_data.get("displayName").and_then(|v| v.as_str()) {
                self.display_name = Some(name.to_string());
            }
        }

        if channel_data.get("stream").is_none_or(serde_json::Value::is_null) {
            return Ok(None);
        }

        let mut stream = Stream::from_get_stream(
            Arc::new(RwLock::new(self.clone_shallow())),
            channel_data,
            available_drops_check,
        )?;

        if !stream.drops_enabled {
            match self.fetch_available_drops(twitch).await {
                Ok(campaigns) => {
                    stream.drops_enabled = self.check_drops_enabled(twitch, &campaigns);
                }
                Err(e) => {
                    debug!("AvailableDrops GQL call failed for channel {}: {}", self.login, e);
                }
            }
        }

        Ok(Some(stream))
    }

    /// Fetch the viewer drop campaigns that apply to this channel.
    /// Mirrors the AvailableDrops lookup in Python's get_stream
    /// (reference_app/channel.py:364-370).
    async fn fetch_available_drops(
        &self,
        twitch: &Arc<tokio::sync::Mutex<crate::core::twitch::TwitchClient>>,
    ) -> Result<Vec<serde_json::Value>> {
        let query = gql_queries()["AvailableDrops"]
            .clone()
            .with_variables(serde_json::json!({
                "channelID": self.id.to_string()
            }));

        let op = GQLOperation::from_persisted(&query);
        let response = TwitchClient::shared_gql_request(twitch, vec![op]).await?;

        Ok(response
            .pointer("/data/channel/viewerDropCampaigns")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default())
    }

    /// Fetch the current stream and update game, title and viewers.
    /// Mirrors Python's update_stream (reference_app/channel.py:380-387).
    ///
    /// Returns `true` when the channel is online afterwards.
    pub async fn update_stream(
        &mut self,
        twitch: &Arc<tokio::sync::Mutex<crate::core::twitch::TwitchClient>>,
    ) -> Result<bool> {
        let old_stream = self.stream.take();
        self.stream = self
            .get_stream(twitch)
            .await?
            .map(|s| Arc::new(RwLock::new(s)));

        // `on_channel_update` is an associated function that acquires the client
        // lock in short scopes itself, so we must NOT hold the lock here: a held
        // guard would still be alive when `watch` re-locked the client, and
        // `tokio::sync::Mutex` is not reentrant (self-deadlock).
        crate::core::twitch::TwitchClient::on_channel_update(
            twitch,
            self,
            old_stream,
            self.stream.clone(),
        )
        .await;

        Ok(self.stream.is_some())
    }

    pub fn stream_gql(&self) -> crate::core::twitch::GQLOperation {
        let query = &crate::constants::gql_queries()["GetStreamInfo"];
        crate::core::twitch::GQLOperation::new(&query.operation_name, "")
            .with_query_hash(&query.sha256)
            .with_variables(serde_json::json!({
                "channel": self.login
            }))
    }

    pub fn external_update(
        &mut self,
        twitch: &Arc<tokio::sync::Mutex<crate::core::twitch::TwitchClient>>,
        channel_data: &serde_json::Value,
        available_drops: &[serde_json::Value],
    ) {
        if channel_data.get("stream").is_none() {
            self.stream = None;
            return;
        }

        let channel_arc = Arc::new(RwLock::new(self.clone_shallow()));
        let available_drops_check = twitch.try_lock().map(|s| s.settings.read().available_drops_check()).unwrap_or(false);

        match Stream::from_get_stream(Arc::clone(&channel_arc), channel_data, available_drops_check) {
            Ok(mut stream) => {
                if !stream.drops_enabled {
                    stream.drops_enabled = self.check_drops_enabled(twitch, available_drops);
                }
                self.stream = Some(Arc::new(RwLock::new(stream)));
            }
            Err(e) => {
                debug!("Failed to create stream from external update for {}: {}", self.login, e);
            }
        }
    }

    /// Build an identical copy for handing to a `Stream`, which needs an
    /// `Arc<RwLock<Channel>>` of its own (Python reaches the live object via
    /// `self._twitch`). Only the identity fields matter to `Stream`.
    fn clone_shallow(&self) -> Channel {
        Channel {
            twitch: Arc::clone(&self.twitch),
            id: self.id,
            login: self.login.clone(),
            display_name: self.display_name.clone(),
            spade_url: self.spade_url.clone(),
            stream: None,
            pending_stream_up: None,
            acl_based: self.acl_based,
        }
    }

    /// Check whether any campaign in `available_drops` can earn on this channel.
    /// Mirrors Python's _check_drops_enabled (reference_app/channel.py:326-333)
    /// with `ignore_channel_status=True`.
    fn check_drops_enabled(
        &self,
        twitch: &Arc<tokio::sync::Mutex<crate::core::twitch::TwitchClient>>,
        available_drops: &[serde_json::Value],
    ) -> bool {
        let Ok(client) = twitch.try_lock() else {
            warn!(
                "Could not check drops for {} while the client lock was held",
                self.login
            );
            return false;
        };
        available_drops.iter().any(|drop_data| {
            let Some(campaign_id) = drop_data.get("id").and_then(|v| v.as_str()) else {
                return false;
            };
            client
                .campaigns
                .get(campaign_id)
                .is_some_and(|campaign| campaign.can_earn_channel(self, true))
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
/// Strip the `"url"` keys from a chunk-list response so it can be decoded as
/// JSON. Mirrors Python's `re.sub(r'"url": ?".+}",', '', available_chunks)`
/// (reference_app/channel.py:453).
///
/// The pattern is transcribed as-is, including its greedy `.+}`: Python scans
/// greedily, so a response carrying several `"url"` entries on one line has them
/// removed as a single span. That greedy behaviour is not a bug to fix here —
/// matching Python is the goal.
pub fn remove_url_keys(input: &str) -> String {
    static URL_KEY_RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = URL_KEY_RE.get_or_init(|| {
        regex::Regex::new(r#""url": ?".+}","#).expect("valid regex literal")
    });
    re.replace_all(input, "").into_owned()
}
