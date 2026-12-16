use anyhow::{Context, Result};
use futures::{SinkExt, StreamExt};
use parking_lot::RwLock;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::{Arc, LazyLock, Weak};
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::sync::{oneshot, watch, Mutex, Notify};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::{sleep, sleep_until, timeout, Instant};
use tokio_tungstenite::{connect_async, tungstenite::Message, MaybeTlsStream, WebSocketStream};
use tracing::{info, warn};

use super::twitch::{AuthState, TwitchClient};
use crate::constants::{
    websocket_topics, MAX_WEBSOCKETS, PING_INTERVAL_MINUTES, PING_TIMEOUT_SECONDS, WS_TOPICS_LIMIT,
};
use crate::errors::MinerError;
use crate::utils::{create_nonce, ExponentialBackoff, CHARS_ASCII};

type Topics = HashMap<String, WebsocketTopic>;
type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
const ENDPOINT: &str = "wss://pubsub-edge.twitch.tv/v1";
const PONG_TIMEOUT: Duration = Duration::from_secs(PING_TIMEOUT_SECONDS);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum WebsocketTopic {
    User { topic_type: String, user_id: i64 },
    Channel { topic_type: String, channel_id: i64 },
}

impl fmt::Display for WebsocketTopic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        type Names = HashMap<&'static str, HashMap<&'static str, &'static str>>;
        static NAMES: LazyLock<Names> = LazyLock::new(websocket_topics::topics);
        let (category, name, id) = match self {
            Self::User {
                topic_type,
                user_id,
            } => ("User", topic_type, user_id),
            Self::Channel {
                topic_type,
                channel_id,
            } => ("Channel", topic_type, channel_id),
        };
        write!(f, "{}.{id}", NAMES[category][name.as_str()])
    }
}

impl WebsocketTopic {
    pub(super) fn for_channel(channel_id: i64) -> [Self; 2] {
        ["StreamState", "StreamUpdate"].map(|name| Self::Channel {
            topic_type: name.to_owned(),
            channel_id,
        })
    }

    async fn dispatch(self, twitch: Arc<Mutex<TwitchClient>>, payload: Value) -> Result<()> {
        match self {
            Self::User {
                topic_type,
                user_id,
            } => match topic_type.as_str() {
                "Drops" => TwitchClient::process_drops(&twitch, user_id, &payload).await,
                "Notifications" => TwitchClient::process_notifications(&twitch, &payload).await,
                _ => Ok(()),
            },
            Self::Channel {
                topic_type,
                channel_id,
            } => match topic_type.as_str() {
                "StreamState" => {
                    TwitchClient::process_stream_state(&twitch, channel_id, &payload).await
                }
                "StreamUpdate" => {
                    TwitchClient::process_stream_update(&twitch, channel_id, &payload).await
                }
                _ => Ok(()),
            },
        }
    }
}

struct Worker {
    topics: watch::Sender<Topics>,
    connected: watch::Receiver<bool>,
    reconnect: Arc<Notify>,
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

pub struct Websocket {
    pub idx: usize,
    pub topics: Topics,
    worker: Option<Worker>,
}

impl Websocket {
    pub fn new(idx: usize) -> Self {
        Self {
            idx,
            topics: Topics::new(),
            worker: None,
        }
    }

    pub fn is_connected(&self) -> bool {
        self.worker
            .as_ref()
            .is_some_and(|w| !w.task.is_finished() && *w.connected.borrow())
    }

    pub async fn wait_until_connected(&self) -> Result<()> {
        let worker = self.worker.as_ref().context("Websocket not started")?;
        let mut connected = worker.connected.clone();
        connected.wait_for(|connected| *connected).await?;
        Ok(())
    }

    pub fn request_reconnect(&self) {
        if let Some(worker) = &self.worker {
            worker.reconnect.notify_one();
        }
    }

    fn start_nowait(
        &mut self,
        endpoint: &str,
        twitch: Weak<Mutex<TwitchClient>>,
        auth: Arc<RwLock<AuthState>>,
    ) {
        if self.worker.as_ref().is_some_and(|w| !w.task.is_finished()) {
            return;
        }

        let (topics, updates) = watch::channel(self.topics.clone());
        let (status, connected) = watch::channel(false);
        let (stop, shutdown) = oneshot::channel();
        let reconnect = Arc::new(Notify::new());
        let connection = Connection {
            idx: self.idx,
            endpoint: endpoint.to_owned(),
            twitch,
            auth,
            topics: updates,
            connected: status,
            reconnect: reconnect.clone(),
            handlers: JoinSet::new(),
        };
        self.worker = Some(Worker {
            topics,
            connected,
            stop,
            reconnect,
            task: tokio::spawn(connection.run(shutdown)),
        });
    }

    pub async fn stop(&mut self, remove: bool) -> Result<()> {
        if remove {
            self.topics.clear();
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.stop.send(());
            worker.task.await?;
        }
        Ok(())
    }

    fn publish(&self) {
        if let Some(worker) = &self.worker {
            worker.topics.send_replace(self.topics.clone());
        }
    }

    pub fn add_topics(&mut self, mut topics: HashSet<WebsocketTopic>) -> HashSet<WebsocketTopic> {
        let before = self.topics.len();
        topics.retain(|topic| {
            if self.topics.len() == WS_TOPICS_LIMIT {
                return true;
            }
            self.topics.insert(topic.to_string(), topic.clone());
            false
        });
        if before != self.topics.len() {
            self.publish();
        }
        topics
    }

    pub fn remove_topics(&mut self, topics: &HashSet<String>) {
        let before = self.topics.len();
        self.topics.retain(|key, _| !topics.contains(key));
        if before != self.topics.len() {
            self.publish();
        }
    }
}

struct Connection {
    idx: usize,
    endpoint: String,
    twitch: Weak<Mutex<TwitchClient>>,
    auth: Arc<RwLock<AuthState>>,
    topics: watch::Receiver<Topics>,
    connected: watch::Sender<bool>,
    reconnect: Arc<Notify>,
    handlers: JoinSet<()>,
}

impl Connection {
    async fn run(mut self, mut stop: oneshot::Receiver<()>) {
        let mut backoff = ExponentialBackoff::new(2.0, 0.1, 0.0, 180.0);
        loop {
            let attempt = tokio::select! {
                _ = &mut stop => break,
                result = timeout(Duration::from_secs(30), connect_async(self.endpoint.as_str())) => result,
            };
            match attempt {
                Ok(Ok((mut socket, _))) => {
                    info!("Websocket[{}] connected", self.idx);
                    backoff.reset();
                    self.connected.send_replace(true);
                    let result = tokio::select! {
                        _ = &mut stop => None,
                        result = self.session(&mut socket) => Some(result),
                    };
                    self.connected.send_replace(false);
                    let _ = timeout(Duration::from_secs(2), socket.close(None)).await;
                    match result {
                        None => break,
                        Some(Ok(())) => continue,
                        Some(Err(err)) => warn!("Websocket[{}] disconnected: {err}", self.idx),
                    }
                }
                Ok(Err(err)) => warn!("Websocket[{}] connection failed: {err}", self.idx),
                Err(_) => warn!("Websocket[{}] connection timed out", self.idx),
            }
            tokio::select! {
                _ = &mut stop => break,
                _ = sleep(Duration::from_secs_f64(backoff.next_delay())) => {}
            }
        }
        self.handlers.shutdown().await;
    }

    async fn session(&mut self, socket: &mut Socket) -> Result<()> {
        let mut submitted = HashSet::new();
        let interval = Duration::from_secs(PING_INTERVAL_MINUTES * 60);
        Self::send(socket, json!({"type": "PING"})).await?;
        let mut next_ping = Instant::now() + interval;
        let mut deadline = Some(Instant::now() + PONG_TIMEOUT);
        self.subscribe(socket, &mut submitted).await?;

        loop {
            tokio::select! {
                _ = self.reconnect.notified() => return Ok(()),
                _ = sleep_until(deadline.unwrap_or(next_ping)) => {
                    if deadline.is_some() {
                        warn!("Websocket[{}] PONG timed out", self.idx);
                        return Ok(());
                    }
                    Self::send(socket, json!({"type": "PING"})).await?;
                    next_ping = Instant::now() + interval;
                    deadline = Some(Instant::now() + PONG_TIMEOUT);
                }
                changed = self.topics.changed() => {
                    changed?;
                    self.subscribe(socket, &mut submitted).await?;
                }
                Some(done) = self.handlers.join_next(), if !self.handlers.is_empty() => {
                    if let Err(err) = done {
                        warn!("Websocket[{}] handler failed: {err}", self.idx);
                    }
                }
                frame = socket.next(), if self.handlers.len() < WS_TOPICS_LIMIT => {
                    let text = match frame.transpose()? {
                        Some(Message::Close(_)) | None => return Ok(()),
                        Some(Message::Text(text)) => text,
                        _ => continue,
                    };
                    let Ok(message) = serde_json::from_str::<Value>(&text) else { continue };
                    match message["type"].as_str() {
                        Some("PONG") => deadline = None,
                        Some("RECONNECT") => return Ok(()),
                        Some("MESSAGE") => self.dispatch(&message["data"]),
                        Some("RESPONSE") => {
                            if let Some(error) = message["error"].as_str().filter(|s| !s.is_empty()) {
                                warn!("Websocket[{}] subscription error: {error}", self.idx);
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    async fn send(socket: &mut Socket, message: Value) -> Result<()> {
        timeout(
            PONG_TIMEOUT,
            socket.send(Message::Text(message.to_string())),
        )
        .await??;
        Ok(())
    }

    async fn subscribe(
        &mut self,
        socket: &mut Socket,
        submitted: &mut HashSet<String>,
    ) -> Result<()> {
        let desired: HashSet<String> = self.topics.borrow_and_update().keys().cloned().collect();
        let token = self
            .auth
            .read()
            .access_token
            .clone()
            .filter(|s| !s.is_empty())
            .context("Missing WebSocket access token")?;
        for (action, topics) in [
            (
                "UNLISTEN",
                submitted.difference(&desired).collect::<Vec<_>>(),
            ),
            ("LISTEN", desired.difference(submitted).collect::<Vec<_>>()),
        ] {
            for chunk in topics.chunks(20) {
                Self::send(
                    socket,
                    json!({
                        "type": action,
                        "nonce": create_nonce(CHARS_ASCII, 30),
                        "data": {"topics": chunk, "auth_token": token}
                    }),
                )
                .await?;
            }
        }
        *submitted = desired;
        Ok(())
    }

    fn dispatch(&mut self, data: &Value) {
        let (Some(key), Some(raw)) = (data["topic"].as_str(), data["message"].as_str()) else {
            return;
        };
        let Some(topic) = self.topics.borrow().get(key).cloned() else {
            return;
        };
        let (Some(twitch), Ok(payload)) = (self.twitch.upgrade(), serde_json::from_str(raw)) else {
            return;
        };
        self.handlers.spawn(async move {
            if let Err(err) = topic.dispatch(twitch, payload).await {
                warn!("Websocket event failed: {err}");
            }
        });
    }
}

pub struct WebsocketPool {
    pub websockets: Vec<Websocket>,
    running: bool,
    endpoint: String,
    twitch: Weak<Mutex<TwitchClient>>,
    auth: Arc<RwLock<AuthState>>,
}

impl Default for WebsocketPool {
    fn default() -> Self {
        Self::new()
    }
}

impl WebsocketPool {
    pub fn new() -> Self {
        Self::with_auth(Arc::new(RwLock::new(AuthState::new())))
    }

    pub(super) fn with_auth(auth: Arc<RwLock<AuthState>>) -> Self {
        Self {
            websockets: Vec::new(),
            running: false,
            endpoint: ENDPOINT.to_owned(),
            twitch: Weak::new(),
            auth,
        }
    }

    pub fn set_twitch_client(&mut self, twitch: Arc<Mutex<TwitchClient>>) {
        self.twitch = Arc::downgrade(&twitch);
    }

    pub fn drops_connection(&self) -> Option<watch::Receiver<bool>> {
        let socket = self.websockets.iter().find(|ws| {
            ws.topics.values().any(|topic| {
                matches!(topic, WebsocketTopic::User { topic_type, .. } if topic_type == "Drops")
            })
        })?;
        Some(socket.worker.as_ref()?.connected.clone())
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    pub async fn start(&mut self) -> Result<()> {
        self.running = true;
        for ws in &mut self.websockets {
            ws.start_nowait(&self.endpoint, self.twitch.clone(), self.auth.clone());
        }
        Ok(())
    }

    pub async fn stop(&mut self, clear_topics: bool) -> Result<()> {
        self.running = false;
        let results =
            futures::future::join_all(self.websockets.iter_mut().map(|ws| ws.stop(clear_topics)))
                .await;
        if clear_topics {
            self.websockets.clear();
        }
        results.into_iter().collect()
    }

    pub fn add_topics(&mut self, mut topics: HashSet<WebsocketTopic>) -> Result<()> {
        for ws in &self.websockets {
            for topic in ws.topics.values() {
                topics.remove(topic);
            }
        }
        for idx in 0..MAX_WEBSOCKETS {
            if topics.is_empty() {
                return Ok(());
            }
            if idx == self.websockets.len() {
                self.websockets.push(Websocket::new(idx));
            }
            let ws = &mut self.websockets[idx];
            topics = ws.add_topics(topics);
            if self.running {
                ws.start_nowait(&self.endpoint, self.twitch.clone(), self.auth.clone());
            }
        }
        if !topics.is_empty() {
            return Err(MinerError::unknown("Maximum topics limit reached").into());
        }
        Ok(())
    }

    pub async fn remove_topics(&mut self, topics: HashSet<String>) -> Result<()> {
        if topics.is_empty() {
            return Ok(());
        }
        for ws in &mut self.websockets {
            ws.remove_topics(&topics);
        }
        let total: usize = self.websockets.iter().map(|ws| ws.topics.len()).sum();
        let mut recycled = HashSet::new();
        for mut ws in self.websockets.drain(total.div_ceil(WS_TOPICS_LIMIT)..) {
            recycled.extend(ws.topics.drain().map(|(_, topic)| topic));
            ws.stop(true).await?;
        }
        self.add_topics(recycled)
    }
}

#[cfg(test)]
mod tests;
