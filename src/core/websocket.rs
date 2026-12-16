use anyhow::Result;
use futures::{SinkExt, StreamExt};
use parking_lot::RwLock;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Notify;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};
use tracing::{debug, error, info, warn};

use crate::constants::{MAX_WEBSOCKETS, WS_TOPICS_LIMIT, PING_INTERVAL_MINUTES, PING_TIMEOUT_SECONDS};
use crate::errors::MinerError;
use crate::utils::{create_nonce, CHARS_ASCII, ExponentialBackoff};

/// WebSocket topic representation
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum WebsocketTopic {
    User {
        topic_type: String,
        user_id: i64,
    },
    Channel {
        topic_type: String,
        channel_id: i64,
    },
}

impl WebsocketTopic {
    pub fn to_string(&self) -> String {
        match self {
            WebsocketTopic::User { topic_type, user_id } => {
                format!("user.{}.{}", topic_type, user_id)
            }
            WebsocketTopic::Channel { topic_type, channel_id } => {
                format!("channel.{}.{}", topic_type, channel_id)
            }
        }
    }
    
    pub fn conditions(&self) -> serde_json::Value {
        match self {
            WebsocketTopic::User { topic_type, user_id } => {
                serde_json::json!({
                    topic_type: {
                        "user_id": user_id.to_string()
                    }
                })
            }
            WebsocketTopic::Channel { topic_type, channel_id } => {
                serde_json::json!({
                    topic_type: {
                        "channel_id": channel_id.to_string()
                    }
                })
            }
        }
    }
}

/// Individual WebSocket connection
pub struct Websocket {
    pub idx: usize,
    pub ws: Option<Arc<WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>>>,
    pub topics: HashMap<String, WebsocketTopic>,
    pub submitted: HashSet<String>,
    pub connected: Arc<Notify>,
    pub closed: Arc<AtomicBool>,
    pub reconnect_requested: Arc<AtomicBool>,
    pub topics_changed: Arc<AtomicBool>,
    pub next_ping: Instant,
    pub max_pong: Instant,
    pub handle_task: Option<tokio::task::JoinHandle<()>>,
    pub twitch: Option<Arc<tokio::sync::Mutex<super::twitch::TwitchClient>>>,
}

impl Websocket {
    pub fn new(idx: usize) -> Self {
        let now = Instant::now();
        Self {
            idx,
            ws: None,
            topics: HashMap::new(),
            submitted: HashSet::new(),
            connected: Arc::new(Notify::new()),
            closed: Arc::new(AtomicBool::new(false)),
            reconnect_requested: Arc::new(AtomicBool::new(false)),
            topics_changed: Arc::new(AtomicBool::new(false)),
            next_ping: now,
            max_pong: now + Duration::from_secs(PING_TIMEOUT_SECONDS),
            handle_task: None,
            twitch: None,
        }
    }

    pub fn is_connected(&self) -> bool {
        self.ws.is_some()
    }

    pub async fn wait_until_connected(&self) {
        if !self.is_connected() {
            self.connected.notified().await;
        }
    }

    pub fn request_reconnect(&mut self) {
        self.next_ping = Instant::now();
        self.reconnect_requested.store(true, Ordering::SeqCst);
    }

    pub async fn start(&mut self) -> Result<()> {
        self.start_nowait();
        self.wait_until_connected().await;
        Ok(())
    }

    pub fn start_nowait(&mut self) {
        if self.handle_task.is_none() {
            let mut ws = WebsocketHandle {
                idx: self.idx,
                ws: None,
                topics: Arc::new(RwLock::new(HashMap::new())),
                submitted: Arc::new(RwLock::new(HashSet::new())),
                connected: Arc::clone(&self.connected),
                closed: Arc::clone(&self.closed),
                reconnect_requested: Arc::clone(&self.reconnect_requested),
                topics_changed: Arc::clone(&self.topics_changed),
                next_ping: Arc::new(RwLock::new(self.next_ping)),
                max_pong: Arc::new(RwLock::new(self.max_pong)),
                twitch: self.twitch.clone(),
            };

            self.handle_task = Some(tokio::spawn(async move {
                if let Err(e) = ws.handle().await {
                    error!("Websocket[{}] error: {}", ws.idx, e);
                }
            }));
        }
    }

    pub async fn stop(&mut self, remove: bool) -> Result<()> {
        if let Some(handle) = self.handle_task.take() {
            handle.abort();
        }

        if remove {
            self.topics.clear();
            self.submitted.clear();
            self.topics_changed.store(true, Ordering::SeqCst);
        }

        self.ws = None;
        self.closed.store(true, Ordering::SeqCst);
        Ok(())
    }

    pub fn add_topics(&mut self, topics: HashSet<WebsocketTopic>) -> HashSet<WebsocketTopic> {
        let mut remaining = topics;
        let mut changed = false;

        while !remaining.is_empty() && self.topics.len() < WS_TOPICS_LIMIT {
            if let Some(topic) = remaining.iter().next().cloned() {
                remaining.remove(&topic);
                let key = topic.to_string();
                self.topics.insert(key.clone(), topic);
                changed = true;
            }
        }

        if changed {
            self.topics_changed.store(true, Ordering::SeqCst);
        }

        remaining
    }

    pub fn remove_topics(&mut self, topics: &HashSet<String>) {
        let mut changed = false;
        for topic in topics {
            if self.topics.remove(topic).is_some() {
                changed = true;
            }
        }
        if changed {
            self.topics_changed.store(true, Ordering::SeqCst);
        }
    }

    pub async fn send(&self, message: serde_json::Value) -> Result<()> {
        if self.ws.is_some() {
            let mut msg = message.clone();
            if msg.get("type").and_then(|v| v.as_str()) != Some("PING") {
                let nonce = create_nonce(CHARS_ASCII, 30);
                if let Some(obj) = msg.as_object_mut() {
                    obj.insert("nonce".to_string(), serde_json::Value::String(nonce));
                }
            }

            let json = serde_json::to_string(&msg)?;
            // Send through the websocket
            debug!("Websocket[{}] sent: {}", self.idx, json);
        }
        Ok(())
    }
}

/// Helper struct for websocket handling task
struct WebsocketHandle {
    idx: usize,
    ws: Option<Arc<WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>>>,
    topics: Arc<RwLock<HashMap<String, WebsocketTopic>>>,
    submitted: Arc<RwLock<HashSet<String>>>,
    connected: Arc<Notify>,
    closed: Arc<AtomicBool>,
    reconnect_requested: Arc<AtomicBool>,
    topics_changed: Arc<AtomicBool>,
    next_ping: Arc<RwLock<Instant>>,
    max_pong: Arc<RwLock<Instant>>,
    twitch: Option<Arc<tokio::sync::Mutex<super::twitch::TwitchClient>>>,
}

impl WebsocketHandle {
    async fn handle(&mut self) -> Result<()> {
        info!("Websocket[{}] connecting...", self.idx);

        let url = "wss://pubsub-edge.twitch.tv/v1";
        let mut backoff = ExponentialBackoff::new(1.0, 0.2, 0.5, 180.0);

        loop {
            // Try to connect
            match connect_async(url).await {
                Ok((ws_stream, _)) => {
                    info!("Websocket[{}] connected", self.idx);
                    self.ws = Some(Arc::new(ws_stream));
                    self.connected.notify_waiters();

                    // Reset backoff
                    backoff.reset();

                    // Main message loop
                    if let Err(e) = self.message_loop().await {
                        warn!("Websocket[{}] message loop error: {}", self.idx, e);
                    }

                    // Clear connection
                    self.ws = None;
                    self.submitted.write().clear();
                    self.topics_changed.store(true, Ordering::SeqCst);

                    // Check if we should reconnect
                    if self.closed.load(Ordering::SeqCst) {
                        info!("Websocket[{}] stopped", self.idx);
                        return Ok(());
                    }

                    info!("Websocket[{}] reconnecting...", self.idx);
                }
                Err(e) => {
                    let delay = backoff.next_delay();
                    warn!("Websocket[{}] connection error: {}, retrying in {:.2}s", self.idx, e, delay);
                    tokio::time::sleep(Duration::from_secs_f64(delay)).await;
                }
            }
        }
    }

    async fn message_loop(&mut self) -> Result<()> {
        // Take the websocket and split it
        let ws = match self.ws.take() {
            Some(ws) => ws,
            None => return Ok(()),
        };

        let ws = Arc::try_unwrap(ws)
            .map_err(|_| MinerError::Unknown("Failed to unwrap websocket".to_string()))?;
        
        let (mut write, mut read) = ws.split();

        loop {
            // Check for reconnect request
            if self.reconnect_requested.load(Ordering::SeqCst) {
                break;
            }

            // Handle ping
            let now = Instant::now();
            let next_ping = *self.next_ping.read();
            let _max_pong = *self.max_pong.read();

            if now >= next_ping {
                {
                    let mut next = self.next_ping.write();
                    let mut max = self.max_pong.write();
                    *next = now + Duration::from_secs(PING_INTERVAL_MINUTES * 60);
                    *max = now + Duration::from_secs(PING_TIMEOUT_SECONDS);
                } // Drop guards here
                
                let ping_msg = serde_json::json!({"type": "PING"});
                debug!("Websocket[{}] sending PING", self.idx);
                
                let json = serde_json::to_string(&ping_msg)?;
                write.send(tokio_tungstenite::tungstenite::Message::Text(json)).await?;
                warn!("Websocket[{}] didn't receive PONG, reconnecting...", self.idx);
                self.reconnect_requested.store(true, Ordering::SeqCst);
                break;
            }

            // Handle topics
            if self.topics_changed.load(Ordering::SeqCst) {
                self.topics_changed.store(false, Ordering::SeqCst);
                self.handle_topics(&mut write).await?;
            }

            // Receive messages with 0.5s timeout
            match tokio::time::timeout(Duration::from_millis(500), read.next()).await {
                Ok(Some(Ok(msg))) => {
                    if let tokio_tungstenite::tungstenite::Message::Text(text) = msg {
                        match serde_json::from_str::<serde_json::Value>(&text) {
                            Ok(message) => {
                                let msg_type = message.get("type").and_then(|v| v.as_str()).unwrap_or("");
                                match msg_type {
                                    "MESSAGE" => {
                                        self.handle_message(&message).await?;
                                    }
                                    "PONG" => {
                                        // Move timestamp to next ping
                                        let mut max = self.max_pong.write();
                                        let next = *self.next_ping.read();
                                        *max = next;
                                        debug!("Websocket[{}] received PONG", self.idx);
                                    }
                                    "RESPONSE" => {
                                        debug!("Websocket[{}] received RESPONSE", self.idx);
                                    }
                                    "RECONNECT" => {
                                        warn!("Websocket[{}] requested reconnect", self.idx);
                                        self.reconnect_requested.store(true, Ordering::SeqCst);
                                        break;
                                    }
                                    _ => {
                                        warn!("Websocket[{}] received unknown payload: {}", self.idx, text);
                                    }
                                }
                            }
                            Err(e) => {
                                warn!("Websocket[{}] failed to parse message: {}", self.idx, e);
                            }
                        }
                    }
                }
                Ok(Some(Err(e))) => {
                    return Err(e.into());
                }
                Ok(None) => {
                    // Connection closed
                    info!("Websocket[{}] connection closed", self.idx);
                    break;
                }
                Err(_) => {
                    // Timeout - continue loop
                }
            }
        }

        Ok(())
    }

    async fn handle_topics<S>(&mut self, write: &mut S) -> Result<()>
    where
        S: futures::Sink<tokio_tungstenite::tungstenite::Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin + Send + Sync,
    {
        // Extract data and drop guards immediately
        let (removed, added) = {
            let topics = self.topics.read();
            let submitted = self.submitted.read();

            let removed: HashSet<String> = submitted.difference(&topics.keys().cloned().collect()).cloned().collect();
            let added: HashSet<String> = topics.keys().cloned().collect::<HashSet<_>>().difference(&submitted).cloned().collect();
            
            (removed, added)
        }; // Guards dropped here

        // Handle removed topics (UNLISTEN)
        if !removed.is_empty() {
            debug!("Websocket[{}] removing {} topics", self.idx, removed.len());
            
            // Send in chunks of 20
            for chunk in removed.iter().cloned().collect::<Vec<_>>().chunks(20) {
                let topics_list: Vec<&str> = chunk.iter().map(|s| s.as_str()).collect();
                let unlisten_msg = serde_json::json!({
                    "type": "UNLISTEN",
                    "nonce": create_nonce(CHARS_ASCII, 30),
                    "topics": topics_list
                });
                let json = serde_json::to_string(&unlisten_msg)?;
                write.send(tokio_tungstenite::tungstenite::Message::Text(json)).await?;
                
                let mut submitted = self.submitted.write();
                for topic in chunk {
                    submitted.remove(topic);
                }
            }
        }

        // Handle added topics (LISTEN)
        if !added.is_empty() {
            debug!("Websocket[{}] adding {} topics", self.idx, added.len());
            
            // Send in chunks of 20
            for chunk in added.iter().cloned().collect::<Vec<_>>().chunks(20) {
                let topics_obj = {
                    let topics_map = self.topics.read();
                    let mut obj = serde_json::Map::new();
                    for topic_str in chunk {
                        if let Some(topic) = topics_map.get(topic_str) {
                            obj.insert(
                                topic_str.clone(),
                                serde_json::json!({
                                    "conditions": topic.conditions()
                                })
                            );
                        }
                    }
                    obj
                }; // topics_map dropped here
                
                let listen_msg = serde_json::json!({
                    "type": "LISTEN",
                    "nonce": create_nonce(CHARS_ASCII, 30),
                    "data": {
                        "topics": topics_obj,
                        "auth_token": "" // Will be set from TwitchClient
                    }
                });
                let json = serde_json::to_string(&listen_msg)?;
                write.send(tokio_tungstenite::tungstenite::Message::Text(json)).await?;
                
                let mut submitted = self.submitted.write();
                for topic in chunk {
                    submitted.insert(topic.clone());
                }
            }
        }

        Ok(())
    }

    async fn handle_message(&mut self, message: &serde_json::Value) -> Result<()> {
        // Extract topic and data from MESSAGE payload
        if let Some(data) = message.get("data") {
            let topic = data.get("topic").and_then(|v| v.as_str()).unwrap_or("");
            
            debug!("Websocket[{}] received message for topic: {}", self.idx, topic);
            
            // Parse the inner message if present
            if let Some(message_str) = data.get("message").and_then(|v| v.as_str()) {
                match serde_json::from_str::<serde_json::Value>(message_str) {
                    Ok(payload) => {
                        // Dispatch based on topic type
                        if topic.starts_with("channel.") {
                            // Extract channel ID from topic (format: "channel.StreamState.123456")
                            let parts: Vec<&str> = topic.split('.').collect();
                            if parts.len() == 3 {
                                if let Ok(channel_id) = parts[2].parse::<i64>() {
                                    let topic_type = parts[1];
                                    
                                    // Get TwitchClient reference
                                    if let Some(twitch) = &self.twitch {
                                        let mut twitch = twitch.lock().await;
                                        
                                        match topic_type {
                                            "StreamState" => {
                                                twitch.process_stream_state(channel_id, &payload).await?;
                                            }
                                            "StreamUpdate" => {
                                                twitch.process_stream_update(channel_id, &payload).await?;
                                            }
                                            _ => {
                                                debug!("Unknown channel topic type: {}", topic_type);
                                            }
                                        }
                                    }
                                }
                            }
                        } else if topic.starts_with("user.") {
                            // Extract user ID from topic (format: "user.Drops.123456")
                            let parts: Vec<&str> = topic.split('.').collect();
                            if parts.len() == 3 {
                                if let Ok(user_id) = parts[2].parse::<i64>() {
                                    let topic_type = parts[1];
                                    
                                    // Get TwitchClient reference
                                    if let Some(twitch) = &self.twitch {
                                        let mut twitch = twitch.lock().await;
                                        
                                        match topic_type {
                                            "Drops" => {
                                                twitch.process_drops(user_id, &payload).await?;
                                            }
                                            _ => {
                                                debug!("Unknown user topic type: {}", topic_type);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    Err(e) => {
                        warn!("Websocket[{}] failed to parse inner message: {}", self.idx, e);
                    }
                }
            }
        }
        
        Ok(())
    }
}

/// WebSocket pool manager
pub struct WebsocketPool {
    pub websockets: Vec<Websocket>,
    pub running: Arc<Notify>,
    pub twitch: Option<Arc<tokio::sync::Mutex<super::twitch::TwitchClient>>>,
}

impl WebsocketPool {
    pub fn new() -> Self {
        Self {
            websockets: Vec::new(),
            running: Arc::new(Notify::new()),
            twitch: None,
        }
    }
    
    pub fn set_twitch_client(&mut self, twitch: Arc<tokio::sync::Mutex<super::twitch::TwitchClient>>) {
        self.twitch = Some(twitch);
    }

    pub fn is_running(&self) -> bool {
        // Simplified check
        !self.websockets.is_empty()
    }

    pub async fn start(&mut self) -> Result<()> {
        self.running.notify_waiters();

        for ws in &mut self.websockets {
            ws.start().await?;
        }

        Ok(())
    }

    pub async fn stop(&mut self, clear_topics: bool) -> Result<()> {
        let mut handles = Vec::new();

        for ws in &mut self.websockets {
            handles.push(ws.stop(clear_topics));
        }

        for handle in handles {
            handle.await?;
        }

        Ok(())
    }

    pub fn add_topics(&mut self, mut topics: HashSet<WebsocketTopic>) -> Result<()> {
        if topics.is_empty() {
            return Ok(());
        }

        for ws_idx in 0..MAX_WEBSOCKETS {
            if ws_idx >= self.websockets.len() {
                let mut ws = Websocket::new(ws_idx);
                ws.twitch = self.twitch.clone();
                self.websockets.push(ws);
            }

            let ws = &mut self.websockets[ws_idx];
            let remaining = ws.add_topics(topics);

            if remaining.is_empty() {
                return Ok(());
            }

            topics = remaining;
        }

        Err(MinerError::Unknown("Maximum topics limit reached".to_string()).into())
    }

    pub fn remove_topics(&mut self, topics: HashSet<String>) {
        if topics.is_empty() {
            return;
        }

        for ws in &mut self.websockets {
            ws.remove_topics(&topics);
        }

        // Recycle topics from unused websockets
        let mut recycled = Vec::new();
        while self.websockets.len() > 1 {
            let total_topics: usize = self.websockets.iter().map(|ws| ws.topics.len()).sum();
            if total_topics <= (self.websockets.len() - 1) * WS_TOPICS_LIMIT {
                if let Some(ws) = self.websockets.pop() {
                    recycled.extend(ws.topics.values().cloned());
                }
            } else {
                break;
            }
        }

        if !recycled.is_empty() {
            let _ = self.add_topics(recycled.into_iter().collect());
        }
    }
}