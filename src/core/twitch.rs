use anyhow::{Context, Result};
use parking_lot::RwLock;
use reqwest::{Client, cookie::Jar, StatusCode};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use tokio::sync::Notify;
use tracing::{debug, error, info, warn};

use crate::constants::{ClientInfo, client_type, GQLPersistedQuery, State, gql_queries};
use crate::core::channel::{Channel, DropProgress};
use crate::core::inventory::DropsCampaign;
use crate::core::websocket::WebsocketTopic;
use crate::errors::MinerError;
use crate::utils::{ExponentialBackoff, RateLimiter};

/// Authentication state
fn percent_decode(s: &str) -> String {
    let mut out = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(byte) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub struct AuthState {
    pub user_id: Option<i64>,
    pub device_id: Option<String>,
    pub session_id: Option<String>,
    pub access_token: Option<String>,
    pub client_version: Option<String>,
    logged_in: Arc<Notify>,
}

impl AuthState {
    pub fn new() -> Self {
        Self {
            user_id: None,
            device_id: None,
            session_id: None,
            access_token: None,
            client_version: None,
            logged_in: Arc::new(Notify::new()),
        }
    }

    pub fn is_logged_in(&self) -> bool {
        self.user_id.is_some() && self.access_token.is_some()
    }

    /// Validate and potentially refresh authentication state
    pub async fn validate(&mut self, twitch: &mut TwitchClient) -> Result<()> {
        // Generate session_id if missing
        if self.session_id.is_none() {
            self.session_id = Some(crate::utils::create_nonce(crate::utils::CHARS_HEX_LOWER, 16));
            debug!("Generated session_id: {}", self.session_id.as_ref().unwrap());
        }

        // Try to get device_id from cookies or by making a request
        if self.device_id.is_none() {
            match self.get_device_id(twitch).await {
                Ok(id) => {
                    debug!("Got device_id: {}", id);
                    self.device_id = Some(id);
                }
                Err(e) => {
                    warn!("Failed to get device_id: {}", e);
                }
            }
        }

        // Try to get access_token and user_id
        if self.access_token.is_none() || self.user_id.is_none() {
            match self.get_access_token_and_user_id(twitch).await {
                Ok((access_token, user_id)) => {
                    self.access_token = Some(access_token);
                    self.user_id = Some(user_id);
                    info!("Login successful, user ID: {}", user_id);
                }
                Err(e) => {
                    warn!("Failed to get access_token: {}", e);
                }
            }
        }

        if self.is_logged_in() {
            debug!("Auth state is valid");
        } else {
            debug!("Auth state is incomplete, will need to login");
        }

        Ok(())
    }

    async fn get_device_id(&self, twitch: &mut TwitchClient) -> Result<String> {
        // Make a GET request to the client URL to get the unique_id cookie
        let client_url = twitch.client_type.client_url.to_string();
        let headers = self.headers(&twitch.client_type, "", false);
        
        // Use a separate request that doesn't try to parse JSON
        let session = twitch.get_session().await?;
        let mut req = session.request(reqwest::Method::GET, &client_url);
        
        for (key, value) in &headers {
            req = req.header(key.as_str(), value.as_str());
        }
        
        let response = req.send().await?;
        
        if !response.status().is_success() {
            return Err(anyhow::anyhow!("Failed to get device_id: HTTP {}", response.status()));
        }

        // For now, generate a random device_id since we can't easily read cookies
        // In a full implementation, we'd read the unique_id cookie from the jar
        let device_id = crate::utils::create_nonce(crate::utils::CHARS_HEX_LOWER, 32);
        Ok(device_id)
    }

    async fn get_access_token_and_user_id(&mut self, twitch: &mut TwitchClient) -> Result<(String, i64)> {
        // Try to get token from environment variable or cookie file
        if let Some(token) = self.get_auth_token_from_cookie(&twitch.cookies_path) {
            debug!("Found auth token from environment or cookie file");
            
            // Validate the token
            match self.validate_token(twitch, &token).await? {
                Some(user_id) => {
                    debug!("Token validated successfully, user_id: {}", user_id);
                    self.access_token = Some(token.clone());
                    self.user_id = Some(user_id);
                    return Ok((token, user_id));
                }
                None => {
                    warn!("Token validation failed");
                }
            }
        }

        // Try browser login
        info!("No valid token found, starting browser login...");
        let token = self.browser_login(twitch).await?;
        
        // The session was created before the login cookie was added, so its
        // cookie jar is stale; rebuild it so the new token is available.
        twitch.rebuild_session().await?;

        // Validate the token
        match self.validate_token(twitch, &token).await? {
            Some(user_id) => {
                info!("Browser login successful, user_id: {}", user_id);
                self.access_token = Some(token.clone());
                self.user_id = Some(user_id);
                Ok((token, user_id))
            }
            None => {
                Err(anyhow::anyhow!("Browser login token validation failed"))
            }
        }
    }

    /// Perform browser-based login
    ///
    /// Mirrors the Python app's `_browser_login`: opens the real
    /// `https://www.twitch.tv/login` page with `redirect_uri` set to
    /// `https://www.twitch.tv/`, so after login Twitch lands on its own origin
    /// with the token in the URL fragment (`#access_token=...`). Fragments are
    /// never sent to servers, so we also serve a small local page: if the
    /// browser ends up on `127.0.0.1:6346` (e.g. Twitch redirected to a
    /// registered localhost redirect URI), its JS reads the fragment and POSTs
    /// the token back. Additionally, a manual fallback: the user can paste the
    /// full URL (with `#access_token=...`) from the address bar into the local
    /// page's form.
    async fn browser_login(&mut self, twitch: &mut TwitchClient) -> Result<String> {
        let client_info = twitch.client_type().clone();
        let port = 6346u16;

        let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
            .await
            .context("Failed to bind local login server")?;

        // Same redirect URI the Python app uses for the ANDROID_APP client:
        // "https://www.twitch.tv/" exactly.
        let login_url = format!(
            "https://www.twitch.tv/login?client_id={}&redirect_params=client_id%3D{}%26redirect_uri%3D{}%26response_type%3Dtoken",
            client_info.client_id,
            client_info.client_id,
            urlencoding::encode("https://www.twitch.tv/")
        );

        info!("Opening browser for login...");
        info!("Login URL: {}", login_url);

        if let Err(e) = webbrowser::open(&login_url) {
            return Err(anyhow::anyhow!("Failed to open browser: {}", e));
        }

        info!("Waiting for login to complete in the browser...");

        let token = tokio::time::timeout(
            Duration::from_secs(300),
            Self::wait_for_login(listener),
        )
        .await
        .context("Timed out waiting for browser login (5 minutes)")??;

        // Save to cookie file
        let cookie_storage = crate::core::cookies::CookieStorage::new(twitch.cookies_path.clone());
        if let Err(e) = cookie_storage.save_cookie("auth-token", &token, "www.twitch.tv") {
            warn!("Failed to save auth-token to cookie file: {}", e);
        } else {
            info!("Saved auth-token to cookie file");
        }

        // Also save to tracking store for in-memory use
        let auth_cookie = crate::core::cookies::PersistedCookie {
            name: "auth-token".to_string(),
            value: token.clone(),
            domain: "www.twitch.tv".to_string(),
            path: "/".to_string(),
            expires: None,
            secure: true,
            http_only: false,
        };
        twitch.cookie_store.add_cookie(auth_cookie);
        info!("Added auth-token to cookie tracking store");

        Ok(token)
    }

    const FALLBACK_PAGE_JS: &'static str = r#"
<script>
(function() {
    var hash = window.location.hash.substring(1);
    var params = new URLSearchParams(hash);
    var token = params.get("access_token");
    if (token) {
        fetch("/token?t=" + encodeURIComponent(token))
            .then(function() {
                document.body.innerHTML = "<div style='font-family:sans-serif;padding:2rem'><h2>Login successful</h2><p>You can close this window and return to the miner.</p></div>";
            })
            .catch(function() {});
    }
})();
</script>
"#;

    const FALLBACK_PAGE: &'static str = r#"<!DOCTYPE html>
<html>
<head><meta charset="utf-8"><title>Twitch Drops Miner - Login</title></head>
<body style="font-family:sans-serif;padding:2rem">
<h2>Twitch Drops Miner</h2>
<p>Waiting for login to complete in the browser...</p>
<p>If the browser window closed without finishing, copy the <b>full URL from the
address bar</b> (it should contain <code>#access_token=</code>) and paste it below:</p>
<form onsubmit="return submitUrl()">
<input type="text" id="url" size="80" placeholder="https://www.twitch.tv/#access_token=...">
<button type="submit">Submit</button>
</form>
<p id="status"></p>
<script>
function submitUrl() {
    var url = document.getElementById("url").value;
    var match = url.match(/#access_token=([^&]+)/);
    if (!match) {
        document.getElementById("status").innerText = "No access_token found in that URL.";
        return false;
    }
    fetch("/token?t=" + encodeURIComponent(match[1]))
        .then(function() {
            document.getElementById("status").innerText = "Token received! You can close this window.";
        })
        .catch(function(e) {
            document.getElementById("status").innerText = "Failed: " + e;
        });
    return false;
}
(function() {
    var hash = window.location.hash.substring(1);
    var params = new URLSearchParams(hash);
    var token = params.get("access_token");
    if (token) {
        fetch("/token?t=" + encodeURIComponent(token))
            .then(function() {
                document.body.innerHTML = "<div style='font-family:sans-serif;padding:2rem'><h2>Login successful</h2><p>You can close this window and return to the miner.</p></div>";
            })
            .catch(function() {});
    }
})();
</script>
</body>
</html>"#;

    /// Wait for the login token to arrive on the local server. The token can
    /// arrive either from the URL fragment (if the browser was redirected to
    /// this server) or from the manual paste form on the fallback page.
    async fn wait_for_login(listener: tokio::net::TcpListener) -> Result<String> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        loop {
            let (mut socket, _) = listener.accept().await?;
            let mut buf = vec![0u8; 16 * 1024];
            let n = socket.read(&mut buf).await?;
            if n == 0 {
                continue;
            }
            let request = String::from_utf8_lossy(&buf[..n]);
            let request_line = request.lines().next().unwrap_or("");
            let path = request_line
                .split_whitespace()
                .nth(1)
                .unwrap_or("/")
                .to_string();

            // Token extraction from query string (JS fetch or manual form).
            if path.starts_with("/token") {
                if let Some(token) = path
                    .split_once("?t=")
                    .and_then(|(_, rest)| {
                        let t = rest.split('&').next().unwrap_or("");
                        if t.is_empty() { None } else { Some(percent_decode(t)) }
                    })
                {
                    let body = "ok";
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = socket.write_all(response.as_bytes()).await;
                    let _ = socket.shutdown().await;
                    return Ok(token);
                }
            }

            // Anything else: serve the fallback page (with fragment extractor).
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                Self::FALLBACK_PAGE.len(),
                Self::FALLBACK_PAGE
            );
            let _ = socket.write_all(response.as_bytes()).await;
            let _ = socket.shutdown().await;
        }
    }

    /// Validate an access token via Twitch's OAuth2 validate endpoint
    pub async fn validate_token(&self, twitch: &mut TwitchClient, token: &str) -> Result<Option<i64>> {
        let session = twitch.get_session().await?;
        
        let response = session
            .get("https://id.twitch.tv/oauth2/validate")
            .header("Authorization", format!("OAuth {}", token))
            .send()
            .await
            .context("Failed to validate token")?;

        if !response.status().is_success() {
            warn!("Token validation failed with status: {}", response.status());
            return Ok(None);
        }

        let json: serde_json::Value = response
            .json()
            .await
            .context("Failed to parse token validation response")?;

        // Extract user_id if present (for user tokens). Twitch returns it as a
        // JSON string, so parse it as a string first, then fall back to a
        // number just in case.
        let user_id = json.get("user_id").and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_str().and_then(|s| s.parse::<i64>().ok()))
        });

        Ok(user_id)
    }

    /// Get the access token from the auth-token cookie or environment
    pub fn get_auth_token_from_cookie(&self, cookies_path: &std::path::Path) -> Option<String> {
        // First check the TWITCH_AUTH_TOKEN environment variable
        if let Ok(token) = std::env::var("TWITCH_AUTH_TOKEN") {
            return Some(token);
        }
        
        // Then check the cookie file
        let cookie_storage = crate::core::cookies::CookieStorage::new(cookies_path.to_path_buf());
        if let Some(token) = cookie_storage.get_cookie("auth-token") {
            debug!("Found auth-token in cookie file");
            return Some(token);
        }
        
        None
    }

    pub async fn wait_until_logged_in(&self) {
        if !self.is_logged_in() {
            self.logged_in.notified().await;
        }
    }

    pub fn notify_logged_in(&self) {
        self.logged_in.notify_waiters();
    }

    pub fn invalidate(&mut self) {
        self.access_token = None;
        self.user_id = None;
    }

    pub fn clear(&mut self) {
        self.user_id = None;
        self.device_id = None;
        self.session_id = None;
        self.access_token = None;
        self.client_version = None;
    }

    pub fn headers(&self, client_type: &crate::constants::ClientInfo, user_agent: &str, gql: bool) -> Vec<(String, String)> {
        let mut headers = vec![
            ("Accept".to_string(), "*/*".to_string()),
            ("Accept-Encoding".to_string(), "gzip".to_string()),
            ("Accept-Language".to_string(), "en-US".to_string()),
            ("Cache-Control".to_string(), "no-cache".to_string()),
            ("Pragma".to_string(), "no-cache".to_string()),
            ("Client-Id".to_string(), client_type.client_id.clone()),
            ("User-Agent".to_string(), user_agent.to_string()),
        ];

        if let Some(ref device_id) = self.device_id {
            headers.push(("X-Device-Id".to_string(), device_id.clone()));
        }

        if gql {
            if let Some(ref access_token) = self.access_token {
                headers.push(("Authorization".to_string(), format!("OAuth {}", access_token)));
            }
        }

        headers
    }
}

/// GQL operation
#[derive(Debug, Clone)]
pub struct GQLOperation {
    pub operation_name: String,
    pub query: String,
    pub variables: Option<serde_json::Value>,
    pub extensions: Option<serde_json::Value>,
}

impl GQLOperation {
    pub fn new(name: &str, query: &str) -> Self {
        Self {
            operation_name: name.to_string(),
            query: query.to_string(),
            variables: None,
            extensions: None,
        }
    }

    pub fn with_query_hash(mut self, hash: &str) -> Self {
        self.extensions = Some(serde_json::json!({
            "persistedQuery": {
                "version": 1,
                "sha256Hash": hash
            }
        }));
        self
    }

    pub fn with_variables(mut self, variables: serde_json::Value) -> Self {
        match &mut self.variables {
            Some(base) => crate::constants::deep_merge_vars_pub(base, &variables),
            None => self.variables = Some(variables),
        }
        self
    }

    /// Build an operation from a persisted-query template.
    /// Mirrors Python's GQLPersistedQuery.with_variables (a deep merge).
    pub fn from_persisted(query: &crate::constants::GQLPersistedQuery) -> Self {
        let mut op = Self::new(&query.operation_name, "").with_query_hash(&query.sha256);
        if let Some(variables) = &query.variables {
            op = op.with_variables(variables.clone());
        }
        op
    }

    /// Build an operation from a raw query, mirroring Python's `GQLQuery`
    /// (reference_app/constants.py:269-280).
    ///
    /// The operation name is left empty because Twitch infers it from the
    /// inline `query` text; no `extensions` block is emitted, since a raw
    /// query has no persisted hash.
    pub fn from_gql_query(query: &crate::constants::GQLQuery) -> Self {
        Self::new("", &query.query).with_variables(query.variables.clone())
    }

    pub fn to_json(&self) -> serde_json::Value {
        let mut obj = serde_json::json!({
            "operationName": self.operation_name,
        });

        // Python's GQLQuery/GQLPersistedQuery are plain dicts
        // (JsonType = Dict[str, Any], reference_app/constants.py:111), so a
        // persisted query serializes without a "query" key and a raw query
        // without an "operationName". Only emit what is actually populated.
        if !self.query.is_empty() {
            obj["query"] = serde_json::Value::String(self.query.clone());
        }

        if let Some(ref vars) = self.variables {
            obj["variables"] = vars.clone();
        }

        if let Some(ref ext) = self.extensions {
            obj["extensions"] = ext.clone();
        }

        obj
    }
}

/// Headless stand-in for the GUI's `CampaignProgress` countdown timer.
///
/// Python's `CampaignProgress` runs `_timer_loop`, counting `_seconds` down from
/// 60 one per second while a drop is actively mining, and exposes
/// `minute_almost_done()` = `_timer_task is None || _seconds <= ALMOST_DONE_SECONDS`
/// (reference_app/gui.py:735-760). The CLI has no GUI event loop, so this type
/// reproduces the same gating from a monotonic deadline: `minute_almost_done`
/// returns true once the current mining minute is within `ALMOST_DONE_SECONDS`
/// of rolling over, or immediately when no drop is mining (mirroring the
/// `_timer_task is None` branch).
#[derive(Debug)]
pub struct WatchTimer {
    /// Monotonic instant at which the current mining minute rolls over. `None`
    /// when no drop is mining (the Python `_timer_task is None` state).
    minute_deadline: Option<std::time::Instant>,
}

impl WatchTimer {
    pub fn new() -> Self {
        Self { minute_deadline: None }
    }

    /// Begin a one-minute countdown, mirroring Python's `start_timer`
    /// (reference_app/gui.py:743-751). Like Python's `if self._timer_task is
    /// None` guard, this is idempotent: an already-running countdown is left
    /// untouched so the minute keeps counting down across watch-loop
    /// iterations instead of being reset on every iteration. Only re-arms once
    /// the current deadline has rolled over (or after `stop_minute`).
    pub fn start_minute(&mut self) {
        if self.minute_almost_done() {
            self.minute_deadline = Some(std::time::Instant::now());
        }
    }

    /// Stop counting down, mirroring Python's `stop_timer` / the
    /// `_timer_task = None` state. After this, `minute_almost_done` is always
    /// true.
    pub fn stop_minute(&mut self) {
        self.minute_deadline = None;
    }

    /// Seconds remaining within the current mining minute, or `None` when no
    /// drop is mining (the `_timer_task is None` state).
    pub fn seconds_remaining(&self) -> Option<u64> {
        let deadline = self.minute_deadline?;
        let elapsed = deadline.elapsed().as_secs();
        // The minute is 60s long; clamp at 0 once it has rolled over.
        Some(60u64.saturating_sub(elapsed))
    }

    /// Faithful port of Python's `CampaignProgress.minute_almost_done`
    /// (reference_app/gui.py:758-760): true when no drop is mining (the
    /// `_timer_task is None` branch) or when the current minute is within
    /// `ALMOST_DONE_SECONDS` of rolling over.
    pub fn minute_almost_done(&self) -> bool {
        match self.seconds_remaining() {
            // No active timer: Python returns true via `_timer_task is None`.
            None => true,
            Some(remaining) => remaining <= crate::constants::ALMOST_DONE_SECONDS,
        }
    }
}

/// Main Twitch client
pub struct TwitchClient {
    pub state: Arc<RwLock<State>>,
    pub state_change: Arc<Notify>,
    pub client_type: ClientInfo,
    pub session: Option<Client>,
    pub auth_state: Arc<RwLock<AuthState>>,
    pub gql_limiter: Arc<RateLimiter>,
    pub gql_queries: HashMap<&'static str, GQLPersistedQuery>,
    pub cookies_path: PathBuf,
    /// GQL endpoint URL. Defaults to Twitch's production endpoint; tests
    /// override it to point at a local mock server.
    pub gql_endpoint: String,
    pub wanted_games: Vec<crate::utils::Game>,
    pub inventory: Vec<crate::core::inventory::DropsCampaign>,
    pub full_cleanup: bool,
    pub drops: HashMap<String, crate::core::inventory::TimedDrop>,
    pub campaigns: HashMap<String, crate::core::inventory::DropsCampaign>,
    pub mnt_triggers: VecDeque<SystemTime>,
    pub channels: HashMap<i64, Arc<tokio::sync::Mutex<crate::core::channel::Channel>>>,
    pub watching_channel: Arc<RwLock<Option<i64>>>,
    pub watching_task: Option<tokio::task::JoinHandle<()>>,
    pub watching_restart: Arc<Notify>,
    pub mnt_task: Option<tokio::task::JoinHandle<()>>,
    pub websocket: Arc<tokio::sync::Mutex<crate::core::websocket::WebsocketPool>>,
    pub self_arc: Arc<tokio::sync::RwLock<Option<Arc<tokio::sync::Mutex<TwitchClient>>>>>,
    pub drop_progress: Arc<RwLock<HashMap<String, DropProgress>>>,
    pending_claims: Arc<parking_lot::Mutex<HashSet<String>>>,
    attempted_instances: HashSet<String>,
    progress_revision: u64,
    pub cookie_store: Arc<crate::core::cookies::TrackingCookieStore>,
    pub settings: Arc<RwLock<crate::settings::Settings>>,
    /// Headless stand-in for the GUI's `CampaignProgress` countdown timer.
    /// Tracks seconds remaining within the current mining minute so the watch
    /// loop can reproduce Python's `minute_almost_done()` gating
    /// (reference_app/gui.py:758-760) without a GUI event loop.
    pub watch_timer: Arc<RwLock<WatchTimer>>,
}

struct PendingClaim {
    pending: Arc<parking_lot::Mutex<HashSet<String>>>,
    drop_id: String,
    instance: String,
    campaign_id: String,
}

impl Drop for PendingClaim {
    fn drop(&mut self) {
        self.pending.lock().remove(&self.drop_id);
    }
}

enum ProgressUpdate {
    Ignored,
    Recorded,
    Completed,
}

impl TwitchClient {
    pub fn new(cookies_path: PathBuf, settings: crate::settings::Settings) -> Self {
        let auth_state = Arc::new(RwLock::new(AuthState::new()));
        let websocket = crate::core::websocket::WebsocketPool::with_auth(Arc::clone(&auth_state));
        Self {
            state: Arc::new(RwLock::new(State::Idle)),
            state_change: Arc::new(Notify::new()),
            client_type: client_type::android_app(),
            session: None,
            auth_state,
            gql_limiter: Arc::new(RateLimiter::new(5, 1)),
            gql_queries: gql_queries(),
            cookies_path,
            gql_endpoint: "https://gql.twitch.tv/gql".to_string(),
            wanted_games: Vec::new(),
            full_cleanup: false,
            inventory: Vec::new(),
            drops: HashMap::new(),
            campaigns: HashMap::new(),
            mnt_triggers: VecDeque::new(),
            channels: HashMap::new(),
            watching_channel: Arc::new(RwLock::new(None)),
            watching_task: None,
            watching_restart: Arc::new(Notify::new()),
            mnt_task: None,
            websocket: Arc::new(tokio::sync::Mutex::new(websocket)),
            self_arc: Arc::new(tokio::sync::RwLock::new(None)),
            drop_progress: Arc::new(RwLock::new(HashMap::new())),
            pending_claims: Arc::default(),
            attempted_instances: HashSet::new(),
            progress_revision: 0,
            cookie_store: Arc::new(crate::core::cookies::TrackingCookieStore::new()),
            settings: Arc::new(RwLock::new(settings)),
            watch_timer: Arc::new(RwLock::new(WatchTimer::new())),
        }
    }

    /// Set the self_arc reference (must be called after creating Arc<Mutex<TwitchClient>>)
    pub async fn set_self_arc(&self, arc: Arc<tokio::sync::Mutex<TwitchClient>>) {
        *self.self_arc.write().await = Some(arc);
    }

    /// Get the self_arc reference, panicking if it was never set
    pub async fn self_arc(&self) -> Arc<tokio::sync::Mutex<TwitchClient>> {
        self.self_arc
            .read()
            .await
            .clone()
            .expect("self_arc not set; call set_self_arc() after construction")
    }

    /// Get or create HTTP session with cookie support
    pub async fn get_session(&mut self) -> Result<&Client> {
        if let Some(ref session) = self.session {
            return Ok(session);
        }

        // Create tracking cookie store (reuse the one from self)
        let cookie_store = self.cookie_store.clone();

        // Load cookies from file if it exists
        let cookie_storage = crate::core::cookies::CookieStorage::new(self.cookies_path.clone());
        if self.cookies_path.exists() {
            match cookie_storage.load_into_tracking_store(&cookie_store) {
                Ok(count) => {
                    debug!("Loaded {} cookies from {:?}", count, self.cookies_path);
                }
                Err(e) => {
                    debug!("Failed to load cookies: {}", e);
                }
            }
        }

        // Create cookie jar with tracking store
        let cookie_jar = Arc::new(Jar::default());
        
        // Load cookies into jar from tracking store
        let cookies = cookie_store.get_cookies();
        for (domain, domain_cookies) in cookies {
            for cookie_data in domain_cookies {
                let mut cookie_str = format!("{}={}", cookie_data.name, cookie_data.value);
                cookie_str.push_str(&format!("; Path={}", cookie_data.path));
                
                if cookie_data.secure {
                    cookie_str.push_str("; Secure");
                }
                if cookie_data.http_only {
                    cookie_str.push_str("; HttpOnly");
                }
                
                let url = format!("{}://{}{}", 
                    if cookie_data.secure { "https" } else { "http" },
                    domain,
                    cookie_data.path
                );
                
                if let Ok(parsed_url) = url.parse::<reqwest::Url>() {
                    cookie_jar.add_cookie_str(&cookie_str, &parsed_url);
                }
            }
        }

        // Create HTTP client
        let client = Client::builder()
            .cookie_provider(cookie_jar)
            .user_agent(&self.client_type.user_agent)
            .timeout(Duration::from_secs(60))
            .connect_timeout(Duration::from_secs(30))
            .build()
            .context("Failed to build HTTP client")?;

        self.session = Some(client);
        Ok(self.session.as_ref().unwrap())
    }

    /// Rebuild the session so cookies added to the tracking store after the
    /// session was created (e.g. the auth-token from a browser login) get
    /// loaded into the cookie jar.
    pub async fn rebuild_session(&mut self) -> Result<()> {
        self.session = None;
        self.get_session().await?;
        Ok(())
    }

    /// Make an HTTP request with retry logic
    pub async fn request(
        &mut self,
        method: reqwest::Method,
        url: &str,
        headers: Vec<(String, String)>,
        body: Option<serde_json::Value>,
    ) -> Result<serde_json::Value> {
        let session = self.get_session().await?;
        Self::request_with_session(session, method, url, headers, body).await
    }

    async fn request_with_session(
        session: &Client,
        method: reqwest::Method,
        url: &str,
        headers: Vec<(String, String)>,
        body: Option<serde_json::Value>,
    ) -> Result<serde_json::Value> {
        let mut backoff = ExponentialBackoff::new(2.0, 0.2, 0.5, 180.0);
        let max_attempts = 10;

        let mut delay = 1.0;
        for attempt in 0..max_attempts {
            debug!("Request: method={}, url={}, attempt={}", method, url, attempt + 1);

            let mut req = session.request(method.clone(), url);

            // Add headers
            for (key, value) in &headers {
                req = req.header(key.as_str(), value.as_str());
            }

            // Add body if present
            if let Some(ref json_body) = body {
                req = req.json(json_body);
            }

            match req.send().await {
                Ok(response) => {
                    let status = response.status();

                    if status < StatusCode::INTERNAL_SERVER_ERROR {
                        let json = response.json::<serde_json::Value>().await?;
                        return Ok(json);
                    }

                    // Server error, retry
                    info!("Server error ({}), retrying in {:.2}s", status, delay);
                    tokio::time::sleep(Duration::from_secs_f64(delay)).await;
                    delay = backoff.next_delay();
                }
                Err(e) => {
                    if attempt + 1 >= max_attempts {
                        return Err(MinerError::Request(e.to_string()).into());
                    }

                    info!("Request failed: {}, retrying in {:.2}s", e, delay);
                    tokio::time::sleep(Duration::from_secs_f64(delay)).await;
                    delay = backoff.next_delay();
                }
            }
        }

        Err(MinerError::Request("Max retry attempts exceeded".to_string()).into())
    }

    /// Make a GQL request
    pub async fn gql_request(&mut self, ops: Vec<GQLOperation>) -> Result<serde_json::Value> {
        self.gql_transport().await?.send(ops).await
    }

    pub(super) async fn shared_gql_request(
        twitch: &Arc<tokio::sync::Mutex<Self>>,
        ops: Vec<GQLOperation>,
    ) -> Result<serde_json::Value> {
        let transport = twitch.lock().await.gql_transport().await?;
        transport.send(ops).await
    }

    async fn gql_transport(&mut self) -> Result<GqlTransport> {
        Ok(GqlTransport {
            session: self.get_session().await?.clone(),
            headers: self.auth_state.read().headers(
                &self.client_type,
                &self.client_type.user_agent,
                true,
            ),
            limiter: Arc::clone(&self.gql_limiter),
            endpoint: self.gql_endpoint.clone(),
        })
    }
}

struct GqlTransport {
    session: Client,
    headers: Vec<(String, String)>,
    limiter: Arc<RateLimiter>,
    endpoint: String,
}

mod gql;

impl TwitchClient {
    pub async fn fetch_campaigns(
        &mut self,
        campaigns_chunk: Vec<(String, serde_json::Value)>,
    ) -> Result<HashMap<String, serde_json::Value>> {
        let user_id = self.get_auth().await?.user_id.context("Missing campaign user ID")?;
        self.gql_transport().await?.fetch_campaigns(user_id, campaigns_chunk).await
    }

    pub async fn fetch_inventory(&mut self) -> Result<()> {
        let user_id = self.auth_state.read().user_id.context("Missing campaign user ID")?;
        let inventory = self.gql_transport().await?.load_inventory(&self.self_arc().await, user_id).await?;
        self.commit_inventory(inventory).await
    }

    pub async fn refresh_inventory(twitch: &Arc<tokio::sync::Mutex<Self>>) -> Result<()> {
        let progress = |drop: &crate::core::inventory::TimedDrop| {
            (drop.real_current_minutes, drop.base.is_claimed, drop.base.claim_id.clone())
        };
        let (transport, user_id, before) = {
            let mut client = twitch.lock().await;
            let user_id = client.auth_state.read().user_id.context("Missing campaign user ID")?;
            let before: HashMap<_, _> = client.drops.iter()
                .map(|(id, drop)| (id.clone(), progress(drop)))
                .collect();
            (client.gql_transport().await?, user_id, before)
        };
        let mut inventory = transport.load_inventory(twitch, user_id).await?;
        let mut client = twitch.lock().await;
        for campaign in &mut inventory {
            for (id, drop) in &mut campaign.timed_drops {
                let Some(current) = client.drops.get(id) else { continue };
                let Some(previous) = before.get(id) else { continue };
                if *previous != progress(current) && !drop.base.is_claimed {
                    drop.real_current_minutes = current.real_current_minutes.min(drop.required_minutes);
                    drop.extra_current_minutes = current.extra_current_minutes;
                    drop.base.is_claimed = current.base.is_claimed;
                    drop.base.claim_id.clone_from(&current.base.claim_id);
                }
            }
        }
        client.commit_inventory(inventory).await
    }
}

impl GqlTransport {
    async fn fetch_campaigns(
        &self,
        user_id: i64,
        chunk: Vec<(String, serde_json::Value)>,
    ) -> Result<HashMap<String, serde_json::Value>> {
        let query = &gql_queries()["CampaignDetails"];
        let operations = chunk.iter().map(|(id, _)| {
            GQLOperation::from_persisted(query).with_variables(serde_json::json!({
                "channelLogin": user_id.to_string(), "dropID": id
            }))
        }).collect();
        let responses = self.send_batch(operations).await;
        let mut campaigns = HashMap::new();
        let mut failure = None;
        for ((id, summary), result) in chunk.into_iter().zip(responses) {
            match result {
                Ok(mut response) => {
                    campaigns.insert(id, summary);
                    if let Some(details) = response.pointer_mut("/data/user/dropCampaign") {
                        if let Some(id) = details["id"].as_str() {
                            Self::merge_campaign(&mut campaigns, id.to_owned(), details.take());
                        }
                    }
                }
                Err(err) => failure = Some(err),
            }
        }
        if campaigns.is_empty() {
            if let Some(err) = failure {
                return Err(err);
            }
        }
        Ok(campaigns)
    }

    fn merge_campaign(
        campaigns: &mut HashMap<String, serde_json::Value>,
        id: String,
        mut details: serde_json::Value,
    ) {
        if let Some(primary) = campaigns.get(&id) {
            crate::constants::deep_merge_vars_pub(&mut details, primary);
        }
        campaigns.insert(id, details);
    }

    async fn load_inventory(
        &self,
        twitch: &Arc<tokio::sync::Mutex<TwitchClient>>,
        user_id: i64,
    ) -> Result<Vec<DropsCampaign>> {
        info!("Fetching inventory");
        let queries = gql_queries();
        let response = self.send(vec![GQLOperation::from_persisted(&queries["Inventory"])]).await?;
        let inventory = response.pointer("/data/currentUser/inventory")
            .filter(|data| data.is_object()).context("Missing inventory data")?;

        let ongoing_campaigns = inventory
            .get("dropCampaignsInProgress")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();

        // Extract claimed benefits
        let game_event_drops = inventory
            .get("gameEventDrops")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();

        let claimed_benefits: HashMap<String, chrono::DateTime<chrono::Utc>> = game_event_drops
            .iter()
            .filter_map(|b| {
                let id = b.get("id").and_then(|v| v.as_str())?.to_string();
                let last_awarded = b.get("lastAwardedAt").and_then(|v| v.as_str())?;
                let datetime = crate::utils::timestamp(last_awarded)?;
                Some((id, datetime))
            })
            .collect();

        // Build inventory_data map
        let mut inventory_data: HashMap<String, serde_json::Value> = HashMap::new();
        for campaign in ongoing_campaigns {
            if let Some(id) = campaign.get("id").and_then(|v| v.as_str()) {
                inventory_data.insert(id.to_string(), campaign.clone());
            }
        }

        // Fetch available campaigns
        let response = self.send(vec![GQLOperation::from_persisted(&queries["Campaigns"])]).await?;
        let available_list = response.pointer("/data/currentUser/dropCampaigns")
            .context("Missing campaign dashboard")?;
        let available_list = available_list.as_array().map(Vec::as_slice).unwrap_or_default();

        let applicable_statuses = ["ACTIVE", "UPCOMING"];
        let available_campaigns: HashMap<String, serde_json::Value> = available_list
            .iter()
            .filter_map(|c| {
                let id = c.get("id").and_then(|v| v.as_str())?;
                let status = c.get("status").and_then(|v| v.as_str())?;
                if applicable_statuses.contains(&status) {
                    Some((id.to_string(), c.clone()))
                } else {
                    None
                }
            })
            .collect();

        // Fetch detailed data for each campaign in chunks
        debug!("Fetching campaign details");
        let campaigns_vec: Vec<(String, serde_json::Value)> = available_campaigns.into_iter().collect();
        let chunks: Vec<Vec<(String, serde_json::Value)>> = crate::utils::chunk(&campaigns_vec, 20);

        let mut failure = None;
        for chunk in chunks {
            match self.fetch_campaigns(user_id, chunk).await {
                Ok(chunk_data) => {
                    for (id, data) in chunk_data {
                        Self::merge_campaign(&mut inventory_data, id, data);
                    }
                }
                Err(err) => failure = Some(err),
            }
        }

        let inventory: Vec<_> = inventory_data.values().filter_map(|data| {
            DropsCampaign::new(twitch.clone(), data, claimed_benefits.clone()).ok()
        }).collect();
        if inventory.is_empty() {
            if let Some(err) = failure {
                return Err(err);
            }
        }
        Ok(inventory)
    }
}

impl TwitchClient {
    async fn commit_inventory(&mut self, inventory: Vec<DropsCampaign>) -> Result<()> {
        self.inventory = inventory;
        self.attempted_instances.clear();
        self.campaigns.clear();
        self.drops.clear();
        for index in 0..self.inventory.len() {
            self.sync_campaign(index);
        }
        self.drop_progress
            .write()
            .retain(|id, _| self.drops.contains_key(id));

        // Populate mnt_triggers with campaign time triggers (Python: twitch.py:1570-1609)
        self.mnt_triggers.clear();
        let mut switch_triggers: std::collections::HashSet<chrono::DateTime<chrono::Utc>> = std::collections::HashSet::new();
        let next_hour = chrono::Utc::now() + chrono::Duration::hours(1);
        
        for campaign in &self.inventory {
            // Check if campaign can earn within next hour (campaign_can_earn_within)
            let start = campaign.starts_at;
            let end = campaign.ends_at;
            
            // If campaign can earn within next hour, add its time triggers
            if start < next_hour && end > chrono::Utc::now() {
                switch_triggers.insert(start);
                switch_triggers.insert(end);
                
                // Add drop triggers
                for drop in campaign.drops() {
                    switch_triggers.insert(drop.base.starts_at);
                    switch_triggers.insert(drop.base.ends_at);
                }
            }
        }
        
        // Sort triggers and add to mnt_triggers
        let mut sorted_triggers: Vec<_> = switch_triggers.into_iter().collect();
        sorted_triggers.sort();
        self.mnt_triggers.extend(sorted_triggers.into_iter().map(std::time::SystemTime::from));
        
        // Trim out all triggers that we're already past
        let now = chrono::Utc::now();
        while let Some(&trigger) = self.mnt_triggers.front() {
            let trigger_dt = chrono::DateTime::<chrono::Utc>::from(trigger);
            if trigger_dt <= now {
                self.mnt_triggers.pop_front();
            } else {
                break;
            }
        }

        debug!("Fetched {} campaigns with {} maintenance triggers", self.inventory.len(), self.mnt_triggers.len());

        // Restart maintenance task (Python: twitch.py:1611-1613)
        self.start_maintenance_task().await;

        Ok(())
    }

    async fn stop_maintenance(task: tokio::task::JoinHandle<()>) {
        task.abort();
        if let Err(err) = task.await {
            if err.is_panic() {
                std::panic::resume_unwind(err.into_panic());
            }
        }
    }

    /// Start the maintenance task (Python: twitch.py:1038-1067)
    async fn start_maintenance_task(&mut self) {
        // Cancel existing task if running
        if let Some(task) = self.mnt_task.take() {
            Self::stop_maintenance(task).await;
        }

        let self_arc = self.self_arc().await;
        let mut triggers = std::mem::take(&mut self.mnt_triggers);

        let task = tokio::spawn(async move {
            let now = chrono::Utc::now();
            let next_period = now + chrono::Duration::hours(1);
            
            loop {
                let now = chrono::Utc::now();
                if now >= next_period {
                    break;
                }
                
                let mut next_trigger = next_period;
                
                // Pop triggers that are before the next period
                while let Some(&trigger) = triggers.front() {
                    let trigger_time = chrono::DateTime::<chrono::Utc>::from(trigger);
                    if trigger_time <= next_trigger {
                        triggers.pop_front();
                        next_trigger = trigger_time;
                    } else {
                        break;
                    }
                }
                
                let trigger_type = if next_trigger == next_period {
                    "Reload"
                } else {
                    "Cleanup"
                };
                
                info!(
                    "Maintenance task waiting until: {} ({})",
                    next_trigger.format("%H:%M:%S"),
                    trigger_type
                );
                
                // Sleep until next trigger
                let sleep_duration = (next_trigger - now).to_std().unwrap_or_default();
                tokio::time::sleep(sleep_duration).await;
                
                let now = chrono::Utc::now();
                if now >= next_period {
                    break;
                }
                
                if next_trigger != next_period {
                    info!("Maintenance task requests channels cleanup");
                    self_arc.lock().await.change_state(State::ChannelsCleanup);
                }
            }
            
            // This triggers a restart of this task every (up to) 60 minutes
            info!("Maintenance task requests a reload");
            self_arc.lock().await.change_state(State::InventoryFetch);
        });
        
        self.mnt_task = Some(task);
    }

    /// Fetch channels from ACL (campaign-based)
    pub async fn fetch_acl_channels(&mut self, campaigns: &[crate::core::inventory::DropsCampaign]) -> Result<Vec<serde_json::Value>> {
        // Collect unique ACL channels (id + login) directly from each campaign's
        // `allowed_channels`, mirroring reference_app/inventory.py:352-356.
        let mut by_id: std::collections::HashMap<String, serde_json::Value> =
            std::collections::HashMap::new();

        for campaign in campaigns {
            if campaign.allowed_channels.is_empty() {
                continue;
            }
            for ch in &campaign.allowed_channels {
                let entry = by_id
                    .entry(ch.id.to_string())
                    .or_insert_with(|| serde_json::json!({
                        "id": ch.id,
                        "name": ch.login,
                        "displayName": ch.display_name,
                        "acl_based": true,
                    }));
                // Fill in a real name/displayName if an earlier insert only had an id
                if entry.get("name").and_then(|v| v.as_str()).unwrap_or("").is_empty() {
                    entry["name"] = serde_json::Value::String(ch.login.clone());
                    entry["displayName"] = match &ch.display_name {
                        Some(d) => serde_json::Value::String(d.clone()),
                        None => serde_json::Value::Null,
                    };
                }
            }
        }

        let acl_channels: Vec<serde_json::Value> = by_id.into_values().collect();
        debug!("Found {} ACL channels", acl_channels.len());

        Ok(acl_channels)
    }

    /// Fetch channels from directory (game-based)
    pub async fn fetch_directory_channels(&mut self, games: &[crate::utils::Game]) -> Result<Vec<serde_json::Value>> {
        let mut directory_channels = Vec::new();
        
        // For each game, fetch top channels from directory
        for game in games {
            debug!("Fetching directory channels for game: {}", game.name);
            
            // Use the GameDirectory persisted query
            let directory_query = &self.gql_queries["GameDirectory"];
            
            // Build the operation with the game slug
            let operation = GQLOperation::new(
                &directory_query.operation_name,
                "",
            )
            .with_query_hash(&directory_query.sha256)
            .with_variables(serde_json::json!({
                "limit": 20,
                "slug": game.slug,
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
            }));
            
            // Execute the query
            match self.gql_request(vec![operation]).await {
                Ok(response) => {
                    // Parse the response to extract channels
                    if let Some(game_data) = response.get("data").and_then(|d| d.get("game")) {
                        if let Some(streams) = game_data.get("streams").and_then(|s| s.get("edges")).and_then(|e| e.as_array()) {
                            for stream in streams {
                                if let Some(node) = stream.get("node") {
                                    // Extract broadcaster info
                                    if let Some(broadcaster) = node.get("broadcaster") {
                                        let id = broadcaster.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
                                        let login = broadcaster.get("login").and_then(|v| v.as_str()).unwrap_or("unknown").to_string();
                                        let display_name = broadcaster.get("displayName").and_then(|v| v.as_str()).map(|s| s.to_string());
                                        
                                        let viewers = node.get("viewersCount")
                                            .and_then(|v| v.as_i64())
                                            .unwrap_or(0);
                                        
                                        // Build JSON structure that Channel::from_directory expects
                                        directory_channels.push(serde_json::json!({
                                            "broadcaster": {
                                                "id": id,
                                                "login": login,
                                                "displayName": display_name,
                                            },
                                            "id": node.get("id").and_then(|v| v.as_str()),
                                            "game": game.name,
                                            "viewersCount": viewers,
                                            "broadcastSettings": {
                                                "title": node.get("title").and_then(|v| v.as_str()),
                                            },
                                            "online": true,
                                        }));
                                    }
                                }
                            }
                        }
                    }
                }
                Err(e) => {
                    debug!("Failed to fetch directory channels for {}: {}", game.name, e);
                }
            }
        }
        
        Ok(directory_channels)
    }

    pub async fn get_live_streams(
        &mut self,
        game: &crate::utils::Game,
        limit: i64,
        drops_enabled: bool,
    ) -> Result<Vec<Arc<tokio::sync::Mutex<Channel>>>> {
        self.gql_transport().await?.get_live_streams(&self.self_arc().await, game, limit, drops_enabled).await
    }

    pub async fn bulk_check_online(&mut self, channels: &mut [Arc<tokio::sync::Mutex<Channel>>]) -> Result<()> {
        if channels.is_empty() {
            return Ok(());
        }
        let check = self.settings.read().available_drops_check();
        self.gql_transport().await?.bulk_check_online(&self.self_arc().await, channels, check).await
    }
}

impl GqlTransport {
    async fn get_live_streams(
        &self,
        twitch: &Arc<tokio::sync::Mutex<TwitchClient>>,
        game: &crate::utils::Game,
        limit: i64,
        drops_enabled: bool,
    ) -> Result<Vec<Arc<tokio::sync::Mutex<Channel>>>> {
        let mut filters = Vec::new();
        if drops_enabled {
            filters.push("DROPS_ENABLED");
        }

        // Twitch's directory `streams(first:)` argument must be between 1 and 100.
        let limit = limit.clamp(1, 100);

        let directory_query = &crate::constants::gql_queries()["GameDirectory"];

        // Seed the operation with the base persisted-query variables, then
        // deep-merge the per-call overrides. GQLOperation::with_variables
        // replaces, so we must carry the base forward or the request is sent
        // with an incomplete variable set and Twitch returns no streams.
        let mut base_vars = directory_query
            .variables
            .clone()
            .unwrap_or_else(|| serde_json::json!({}));
        let override_vars = serde_json::json!({
            "limit": limit,
            "slug": game.slug(),
            "options": {
                "includeRestricted": ["SUB_ONLY_LIVE"],
                "systemFilters": filters,
            }
        });
        crate::constants::deep_merge_vars_pub(&mut base_vars, &override_vars);

        let operation = GQLOperation::new(
            &directory_query.operation_name,
            "",
        )
        .with_query_hash(&directory_query.sha256)
        .with_variables(base_vars);

        let response = self.send(vec![operation]).await?;

        let mut channels = Vec::new();
        
        if let Some(game_data) = response.get("data").and_then(|d| d.get("game")) {
            if let Some(streams) = game_data.get("streams").and_then(|s| s.get("edges")).and_then(|e| e.as_array()) {
                for stream in streams {
                    if let Some(node) = stream.get("node") {
                        if let Some(_broadcaster) = node.get("broadcaster") {
                            match Channel::from_directory(
                                Arc::clone(twitch),
                                node,
                                drops_enabled,
                            ) {
                                Ok(channel) => {
                                    channels.push(Arc::new(tokio::sync::Mutex::new(channel)));
                                }
                                Err(e) => {
                                    debug!("Failed to create channel from directory data: {}", e);
                                }
                            }
                        }
                    }
                }
            }
        }

        Ok(channels)
    }

    async fn bulk_check_online(
        &self,
        twitch: &Arc<tokio::sync::Mutex<TwitchClient>>,
        channels: &mut [Arc<tokio::sync::Mutex<Channel>>],
        available_drops_check: bool,
    ) -> Result<()> {
        fn channel_id(data: &serde_json::Value) -> Option<i64> {
            data["id"].as_i64().or_else(|| data["id"].as_str()?.parse().ok())
        }

        // Build GQL operations for each channel. Use an async lock loop rather
        // than blocking_lock(): these mutexes are held across await points
        // elsewhere, so blocking a runtime worker thread here can deadlock.
        let mut stream_gql_ops: Vec<GQLOperation> = Vec::with_capacity(channels.len());
        for ch in channels.iter() {
            let guard = ch.lock().await;
            stream_gql_ops.push(guard.stream_gql());
        }
        debug!("bulk_check_online: collected {} stream_gql ops", stream_gql_ops.len());

        let mut acl_streams_map: std::collections::HashMap<i64, serde_json::Value> = std::collections::HashMap::new();

        // Chunk the operations and execute sequentially
        let stream_gql_chunks: Vec<Vec<GQLOperation>> = crate::utils::chunk(&stream_gql_ops, 20);
        let _dbg_chunk_start = std::time::Instant::now();
        let _dbg_total = stream_gql_chunks.len();
        
        for (dbg_i, chunk) in stream_gql_chunks.into_iter().enumerate() {
            if dbg_i % 20 == 0 {
                debug!(
                    "bulk_check_online chunk {}/{} elapsed={:.1}s",
                    dbg_i + 1,
                    _dbg_total,
                    _dbg_chunk_start.elapsed().as_secs_f64()
                );
            }
            for row in self.send_batch(chunk).await.into_iter().flatten() {
                if let Some(user) = row.pointer("/data/user") {
                    if let Some(id) = channel_id(user) {
                        acl_streams_map.insert(id, user.clone());
                    }
                }
            }
        }

        // If available_drops_check is enabled, fetch available drops for online channels
        let mut acl_available_drops_map: std::collections::HashMap<i64, Vec<serde_json::Value>> = std::collections::HashMap::new();
        
        if available_drops_check {
            let available_gql_ops: Vec<GQLOperation> = acl_streams_map
                .iter()
                .filter_map(|(channel_id, channel_data)| {
                    if channel_data.get("stream").is_some() {
                        let query = &crate::constants::gql_queries()["AvailableDrops"];
                        Some(
                            GQLOperation::new(&query.operation_name, "")
                                .with_query_hash(&query.sha256)
                                .with_variables(serde_json::json!({
                                    "channelID": channel_id.to_string()
                                }))
                        )
                    } else {
                        None
                    }
                })
                .collect();

            if !available_gql_ops.is_empty() {
                let available_gql_chunks: Vec<Vec<GQLOperation>> = crate::utils::chunk(&available_gql_ops, 20);
                
                for chunk in available_gql_chunks {
                    for row in self.send_batch(chunk).await.into_iter().flatten() {
                        if let Some(channel) = row.pointer("/data/channel") {
                            if let Some(id) = channel_id(channel) {
                                let drops = channel["viewerDropCampaigns"].as_array().cloned().unwrap_or_default();
                                acl_available_drops_map.insert(id, drops);
                            }
                        }
                    }
                }
            }
        }

        for channel_arc in channels {
            let channel_id = {
                let channel = channel_arc.lock().await;
                channel.id
            };
            
            if let Some(channel_data) = acl_streams_map.get(&channel_id) {
                if channel_data.get("stream").is_some() {
                    let available_drops = acl_available_drops_map
                        .get(&channel_id)
                        .cloned()
                        .unwrap_or_default();
                    
                    let mut channel = channel_arc.lock().await;
                    channel.external_update(twitch, channel_data, &available_drops);
                }
            }
        }

        Ok(())
    }

}

impl TwitchClient {
    /// Get the authentication state
    pub async fn get_auth(&mut self) -> Result<AuthState> {
        let mut auth_state = self.auth_state.write().clone();
        auth_state.validate(self).await?;
        *self.auth_state.write() = auth_state.clone();
        Ok(auth_state)
    }

    /// Change application state
    pub fn change_state(&self, state: State) {
        let mut current_state = self.state.write();
        if *current_state != State::Exit {
            *current_state = state;
        }
        drop(current_state);
        self.state_change.notify_waiters();
    }

    /// Get current state
    pub fn state(&self) -> State {
        *self.state.read()
    }

    /// Get client type
    pub fn client_type(&self) -> &ClientInfo {
        &self.client_type
    }

    /// Wait until logged in
    pub async fn wait_until_login(&self) {
        let auth_state = self.auth_state.read();
        auth_state.wait_until_logged_in().await;
    }

    /// Save application state
    pub fn save(&self, force: bool) -> Result<()> {
        debug!("Saving application state (force={})", force);
        
        // Save cookies from tracking store
        let cookie_storage = crate::core::cookies::CookieStorage::new(self.cookies_path.clone());
        
        match cookie_storage.save_from_tracking_store(&self.cookie_store) {
            Ok(()) => {
                debug!("Successfully saved cookies to {:?}", self.cookies_path);
            }
            Err(e) => {
                warn!("Failed to save cookies: {}", e);
                if force {
                    return Err(e);
                }
            }
        }
        
        Ok(())
    }

    /// Close the application
    pub fn close(&self) {
        self.change_state(State::Exit);
    }

    /// Prevent closing (for GUI)
    pub fn prevent_close(&self) {
        // TODO: Implement GUI prevent_close
        debug!("Preventing close");
    }

    /// Print message to GUI
    pub fn print(&self, message: &str) {
        info!("{}", message);
    }

    /// Get priority for a channel (0 = highest, MAX_INT = lowest)
    /// Mirrors Python's get_priority (twitch.py:648): returns MAX_INT when the
    /// channel is offline/game-less or streaming a game we don't care about,
    /// otherwise the index of the game in wanted_games.
    pub fn get_priority(&self, channel: &crate::core::channel::Channel) -> i64 {
        let max_int = i64::MAX;
        match channel.game() {
            Some(game) => self
                .wanted_games
                .iter()
                .position(|g| *g == game)
                .map(|pos| pos as i64)
                .unwrap_or(max_int),
            None => max_int,
        }
    }

    /// Get the active campaign for a channel (or the watching channel if none specified).
    /// Mirrors Python's get_active_campaign (twitch.py:1615-1629).
    pub fn get_active_campaign(&self, channel: Option<&crate::core::channel::Channel>) -> Option<crate::core::inventory::DropsCampaign> {
        if self.wanted_games.is_empty() {
            return None;
        }
        
        // Get the channel to check (use watching channel if none specified)
        // We need to handle two cases: channel passed in (reference) or watched channel (need to lock)
        let _channel_guard; // Keep the guard alive if we lock a channel
        let channel_ref = match channel {
            Some(ch) => ch,
            None => {
                // NOTE: This blocking_lock() path is currently dead code — the only
                // caller (line ~2417) always passes Some(&channel_lock). If a future
                // caller passes None from an async context, this will deadlock.
                let watching_id = self.watching_channel.read();
                if let Some(id) = *watching_id {
                    _channel_guard = self.channels.get(&id).map(|ch| ch.blocking_lock());
                    match &_channel_guard {
                        Some(guard) => &*guard,
                        None => return None,
                    }
                } else {
                    return None;
                }
            }
        };
        
        // Find campaigns that can earn on this channel
        let mut campaigns: Vec<crate::core::inventory::DropsCampaign> = self.inventory.iter().filter(|c| {
            c.can_earn(Some(channel_ref))
        }).cloned().collect();
        
        if campaigns.is_empty() {
            return None;
        }
        
        // Sort by remaining_minutes (earlier = more urgent)
        campaigns.sort_by(|a, b| a.remaining_minutes().cmp(&b.remaining_minutes()));
        
        campaigns.into_iter().next()
    }

    /// Determines if the given channel qualifies as a watching candidate.
    /// Mirrors Python's can_watch (twitch.py:1069).
    pub fn can_watch(&self, channel: &crate::core::channel::Channel) -> bool {
        // exit early if stream is offline
        if !channel.online() {
            return false;
        }
        
        // Check if any campaign can earn this channel
        self.inventory.iter().any(|campaign| {
            campaign.can_earn_channel(channel, false)
                && (
                    // limit watching to the games the user wants
                    (channel.game().is_some()
                        && channel.drops_enabled()
                        && channel.game().map(|g| self.wanted_games.contains(&g)).unwrap_or(false))
                    // or the campaign can be earned anywhere (special game)
                    || campaign.game.is_special()
                )
        })
    }

    /// Determines if the given channel qualifies as a switch candidate.
    /// Mirrors Python's should_switch (twitch.py:1091).
    ///
    /// `watching_id` is the currently-watched channel's ID, or `None`.
    pub async fn should_switch_id(&self, channel: &crate::core::channel::Channel, watching_id: Option<i64>) -> bool {
        match watching_id {
            None => self.should_switch(channel, None),
            Some(id) if id == channel.id => false,
            Some(id) => match self.channels.get(&id) {
                Some(watching) => {
                    let watching = watching.lock().await;
                    self.should_switch(channel, Some(&watching))
                }
                None => self.should_switch(channel, None),
            },
        }
    }

    /// Determines if the given channel qualifies as a switch candidate.
    /// Mirrors Python's should_switch (twitch.py:1091).
    pub fn should_switch(
        &self,
        channel: &crate::core::channel::Channel,
        watching_channel: Option<&crate::core::channel::Channel>,
    ) -> bool {
        if !self.can_watch(channel) {
            return false;
        }
        match watching_channel {
            None => return true,
            Some(watching) => {
                if !self.can_watch(watching) {
                    return true;
                }
            }
        }
        let watching = watching_channel.unwrap();
        let channel_order = self.get_priority(channel);
        let watching_order = self.get_priority(watching);
        // this channel's game is higher order than the watching one's
        // or the order is the same and this channel is ACL-based and the watching channel isn't
        channel_order < watching_order
            || (channel_order == watching_order && channel.acl_based > watching.acl_based)
    }

    /// Start watching the given channel.
    /// Mirrors Python's watch (twitch.py:1110).
    pub async fn watch(&self, channel_id: i64, update_status: bool) {
        let name = if update_status {
            match self.channels.get(&channel_id) {
                Some(ch) => Some(ch.lock().await.name().to_string()),
                None => None,
            }
        } else {
            None
        };
        self.set_watching(channel_id, name.as_deref());
    }

    fn set_watching(&self, channel_id: i64, name: Option<&str>) {
        *self.watching_channel.write() = Some(channel_id);
        if let Some(name) = name {
            self.print(&format!("Watching: {}", name));
        }
    }

    /// Stop watching the current channel.
    /// Mirrors Python's stop_watching (twitch.py:1119).
    pub fn stop_watching(&self) {
        {
            let mut watching = self.watching_channel.write();
            *watching = None;
        }
    }

    async fn switch_if_better(client: &Arc<tokio::sync::Mutex<Self>>, channel: &Channel) {
        let (current, watching) = {
            let client = client.lock().await;
            let id = *client.watching_channel.read();
            (id, id.and_then(|id| client.channels.get(&id).cloned()))
        };
        if current == Some(channel.id) {
            return;
        }
        let watching = match watching {
            Some(watching) => Some(watching.lock().await.clone()),
            None => None,
        };
        let client = client.lock().await;
        if *client.watching_channel.read() != current
            || !client.should_switch(channel, watching.as_ref())
        {
            return;
        }
        client.set_watching(channel.id, Some(channel.name()));
        if matches!(client.state(), State::Idle | State::Restart) {
            client.change_state(State::Restart);
        }
    }

    /// React to a channel's stream being created, replaced or dropped.
    /// Mirrors Python's on_channel_update (twitch.py:1181-1237).
    pub async fn on_channel_update(
        client: &Arc<tokio::sync::Mutex<Self>>,
        channel: &crate::core::channel::Channel,
        stream_before: Option<Arc<parking_lot::RwLock<crate::core::channel::Stream>>>,
        stream_after: Option<Arc<parking_lot::RwLock<crate::core::channel::Stream>>>,
    ) {
        match &stream_before {
            None => {
                if stream_after.is_some() {
                    info!("{} goes ONLINE", channel.name());
                    Self::switch_if_better(client, channel).await;
                } else {
                    // Channel was OFFLINE and stays that way
                    debug!("{} stays OFFLINE", channel.name());
                }
            }
            Some(before) => {
                let watching_id = {
                    let guard = client.lock().await;
                    let id = *guard.watching_channel.read();
                    id
                };
                let after_drops = stream_after.as_ref().map(|s| s.read().drops_enabled);
                if watching_id == Some(channel.id) {
                    let can = {
                        let guard = client.lock().await;
                        guard.can_watch(channel)
                    };
                    if !can {
                        // we can't watch it anymore
                        match after_drops {
                            None => {
                                let guard = client.lock().await;
                                guard.print(&format!("{} goes offline", channel.name()));
                            }
                            Some(after) => {
                                info!(
                                    "{} status has been updated, switching... (🎁: {} -> {})",
                                    channel.name(),
                                    drops_flag(before.read().drops_enabled),
                                    drops_flag(after),
                                );
                            }
                        }
                        let guard = client.lock().await;
                        guard.change_state(State::ChannelSwitch);
                    }
                } else if after_drops.is_none() {
                    info!("{} goes OFFLINE", channel.name());
                } else {
                    info!(
                        "{} status has been updated (🎁: {} -> {})",
                        channel.name(),
                        drops_flag(before.read().drops_enabled),
                        drops_flag(after_drops.unwrap()),
                    );
                    Self::switch_if_better(client, channel).await;
                }
            }
        }
    }

    /// Signal the watch loop to restart (pick a new channel sooner).
    /// Mirrors Python's restart_watching (twitch.py:1124).
    pub fn restart_watching(&self) {
        self.watching_restart.notify_waiters();
    }

    /// Check if a campaign can be earned within a future timestamp.
    /// Mirrors Python's DropsCampaign.can_earn_within (inventory.py:488).
    fn campaign_can_earn_within(campaign: &crate::core::inventory::DropsCampaign, stamp: chrono::DateTime<chrono::Utc>) -> bool {
        let now = chrono::Utc::now();
        
        // Check campaign is valid (not expired)
        if !campaign.valid {
            return false;
        }
        
        // Check campaign ends in the future
        if campaign.ends_at <= now {
            return false;
        }
        
        // Check campaign starts before the stamp
        if campaign.starts_at >= stamp {
            return false;
        }
        
        // Check if any drop can be earned within the stamp
        for drop in campaign.drops() {
            // Check drop ends in the future
            if drop.base.ends_at <= now {
                continue;
            }
            
            // Check drop starts before the stamp
            if drop.base.starts_at >= stamp {
                continue;
            }
            
            // If we get here, this drop can be earned within the stamp
            return true;
        }
        
        false
    }

    /// Get the viewers key for a channel (for sorting).
    /// Mirrors Python's _viewers_key (twitch.py:663).
    fn viewers_key(channel: &crate::core::channel::Channel) -> i64 {
        channel.viewers().unwrap_or(-1)
    }

    /// Main run loop
    pub async fn run(twitch: &Arc<tokio::sync::Mutex<Self>>) -> Result<()> {
        let pool = twitch.lock().await.websocket.clone();
        let result = async {
            twitch.lock().await.initialize().await?;
            Self::run_states(twitch).await
        }
        .await;
        pool.lock().await.stop(true).await?;
        result
    }

    async fn initialize(&mut self) -> Result<()> {
        info!("Starting main run loop");

        // Get auth state
        info!("Getting auth state...");
        let auth_state = self.get_auth().await?;
        info!("Got auth state, user_id: {:?}", auth_state.user_id);

        let Some(user_id) = auth_state.user_id else {
            return Err(MinerError::login("Missing Twitch user ID for subscriptions").into());
        };
        if auth_state.access_token.as_deref().is_none_or(str::is_empty) {
            return Err(MinerError::login("Missing Twitch access token for subscriptions").into());
        }
        let mut pool = self.websocket.lock().await;
        pool.start().await?;
        let topics = ["Drops", "Notifications"].map(|name| WebsocketTopic::User {
            topic_type: name.to_owned(),
            user_id,
        });
        pool.add_topics(topics.into())?;
        drop(pool);

        // Change to InventoryFetch state before entering loop
        self.change_state(State::InventoryFetch);
        Ok(())
    }

    async fn run_states(twitch: &Arc<tokio::sync::Mutex<Self>>) -> Result<()> {
        loop {
            let mut client = twitch.lock().await;
            let signal = Arc::clone(&client.state_change);
            let changed = signal.notified();
            match client.state() {
                State::Idle => {
                    client.stop_watching();
                    drop(client);
                    changed.await;
                }
                State::ChannelSwitch => {
                    drop(client);
                    tokio::select! {
                        biased;
                        _ = changed => {}
                        next = Self::switch_channel(twitch) => {
                            let client = twitch.lock().await;
                            if client.state() == State::ChannelSwitch {
                                client.change_state(next);
                            }
                        }
                    }
                }
                State::Restart => {
                    let signal = Arc::clone(&client.watching_restart);
                    let restart = signal.notified();
                    drop(client);
                    tokio::select! {
                        biased;
                        _ = changed => {}
                        _ = restart => {}
                        _ = Self::watch_loop(twitch) => {
                            let client = twitch.lock().await;
                            if client.state() == State::Restart {
                                client.change_state(State::Idle);
                            }
                        }
                    }
                }
                State::Exit => {
                    client.stop_watching();
                    let task = client.mnt_task.take();
                    drop(client);
                    if let Some(task) = task {
                        Self::stop_maintenance(task).await;
                    }
                    return Ok(());
                }
                _ => {
                    drop(client);
                    Self::advance_to_wait(twitch).await?;
                }
            }
        }
    }

    async fn advance_to_wait(twitch: &Arc<tokio::sync::Mutex<Self>>) -> Result<()> {
        loop {
            let mut client = twitch.lock().await;
            let current_state = client.state();
            let signal = client.state_change.clone();
            let changed = signal.notified();
            info!("Current state: {:?}", current_state);

            match current_state {
                State::Idle | State::Restart | State::ChannelSwitch | State::Exit => return Ok(()),
                State::InventoryFetch => {
                    info!("State: InventoryFetch");
                    
                    let pool = client.websocket.clone();
                    drop(client);
                    let fetch = async {
                        let mut pool = pool.lock().await;
                        if !pool.is_running() {
                            pool.start().await?;
                        }
                        drop(pool);
                        Self::refresh_inventory(twitch).await
                    };
                    let result = tokio::select! {
                        biased;
                        _ = changed => continue,
                        result = fetch => result,
                    };
                    let client = twitch.lock().await;
                    if client.state() != current_state {
                        continue;
                    }
                    match result {
                        Ok(()) => {
                            if let Err(e) = client.save(false) {
                                warn!("Failed to save state after inventory fetch: {}", e);
                            }
                        }
                        Err(e) => error!("Failed to fetch inventory: {}", e),
                    }
                    client.change_state(State::GamesUpdate);
                }
                State::GamesUpdate => {
                    let now = chrono::Utc::now();
                    let mut claims = Vec::new();
                    for campaign in client.inventory.iter().filter(|c| now >= c.starts_at) {
                        for drop in campaign.drops().filter(|d| d.base.can_claim(campaign.ends_at)) {
                            claims.push(drop.base.id.clone());
                        }
                    }
                    drop(client);
                    let claim_pending = async {
                        for id in claims {
                            Self::claim_drop(twitch, &id, None).await;
                        }
                    };
                    tokio::select! {
                        biased;
                        _ = changed => continue,
                        _ = claim_pending => {}
                    }
                    let mut client = twitch.lock().await;
                    if client.state() != current_state {
                        continue;
                    }

                    // Sort campaigns based on priority_mode (Python lines 744-755)
                    let mut sorted_campaigns: Vec<crate::core::inventory::DropsCampaign> = client.inventory.clone();
                    let priority_only = {
                        let priority_mode = client.settings.read().priority_mode();
                        priority_mode == crate::constants::PriorityMode::PriorityOnly
                    };
                    if !priority_only {
                        let priority_mode = client.settings.read().priority_mode();
                        match priority_mode {
                            crate::constants::PriorityMode::EndingSoonest => {
                                sorted_campaigns.sort_by_key(|c| c.ends_at);
                            }
                            crate::constants::PriorityMode::LowAvblFirst => {
                                sorted_campaigns.sort_by(|a, b| {
                                    let av = a.availability();
                                    let bv = b.availability();
                                    av.partial_cmp(&bv).unwrap_or(std::cmp::Ordering::Equal)
                                });
                            }
                            _ => {}
                        }
                    }
                    // Secondary sort: priority games first, non-priority last
                    let priority: Vec<String> = {
                        let settings_guard = client.settings.read();
                        settings_guard.priority().to_vec()
                    };
                    {
                        let max_int = i64::MAX;
                        sorted_campaigns.sort_by_key(|c| {
                            priority
                                .iter()
                                .position(|p| p.eq_ignore_ascii_case(&c.game.name))
                                .map(|pos| pos as i64)
                                .unwrap_or(max_int)
                        });
                    }

                    // Figure out which games we want
                    client.wanted_games.clear();

                    // Get settings (exclude, priority, priority_mode)
                    let (exclude, priority, priority_mode) = {
                        let settings = client.settings.read();
                        (
                            settings.exclude().clone(),
                            settings.priority().to_vec(),
                            settings.priority_mode(),
                        )
                    };

                    let priority_only = priority_mode == crate::constants::PriorityMode::PriorityOnly;

                    // Extract games from sorted campaigns
                    for campaign in &sorted_campaigns {
                        let game = campaign.game.clone();
                        let not_excluded = !exclude.contains(&game.name);
                        let in_priority = !priority_only || priority.contains(&game.name);

                        if not_excluded && in_priority && !client.wanted_games.contains(&game) {
                            client.wanted_games.push(game);
                        }
                    }

                    info!("Found {} wanted games", client.wanted_games.len());

                    // Set full cleanup flag for the next ChannelsCleanup pass
                    client.full_cleanup = true;

                    // Restart watching so the watch loop picks up new state
                    client.restart_watching();

                    client.change_state(State::ChannelsCleanup);
                }
                State::ChannelsCleanup => {
                    info!("State: ChannelsCleanup");

                    // Use and reset the full_cleanup flag (Python lines 773, 790)
                    let full_cleanup = client.full_cleanup;
                    client.full_cleanup = false;
                    
                    // Determine which channels to remove
                    let to_remove_channels: Vec<i64> = if client.wanted_games.is_empty() || full_cleanup {
                        // No games selected or full cleanup: remove everything
                        client.channels.keys().cloned().collect()
                    } else {
                        // Remove channels that:
                        // - aren't ACL-based
                        // - and are offline OR online but not streaming a wanted game
                        client.channels
                            .iter()
                            .filter_map(|(channel_id, channel_arc)| {
                                // Block to lock the channel and check its state
                                let should_remove = {
                                    // Use a blocking lock since we're in an async context but need synchronous access
                                    let channel = channel_arc.try_lock();
                                    match channel {
                                        Ok(channel) => {
                                            // Check if channel is ACL-based
                                            if channel.acl_based {
                                                // ACL channels are always kept
                                                false
                                            } else {
                                                // For directory channels, check if offline or streaming a wanted game
                                                if channel.offline() {
                                                    // Offline directory channels are removed
                                                    true
                                                } else {
                                                    // Online: check if streaming a wanted game
                                                    let stream = channel.stream.as_ref();
                                                    if let Some(stream_arc) = stream {
                                                        let stream = stream_arc.read();
                                                        if let Some(ref game) = stream.game {
                                                            // Check if game is in wanted_games
                                                            client.wanted_games.contains(game)
                                                        } else {
                                                            // No game info, remove
                                                            true
                                                        }
                                                    } else {
                                                        // No stream, remove
                                                        true
                                                    }
                                                }
                                            }
                                        }
                                        Err(_) => {
                                            // Lock failed, keep the channel for safety
                                            warn!("Failed to lock channel {} for cleanup check", channel_id);
                                            false
                                        }
                                    }
                                };
                                
                                if should_remove {
                                    Some(*channel_id)
                                } else {
                                    None
                                }
                            })
                            .collect()
                    };
                    
                    if !to_remove_channels.is_empty() {
                        let topics = to_remove_channels.iter().copied()
                            .flat_map(WebsocketTopic::for_channel)
                            .map(|topic| topic.to_string())
                            .collect();
                        client.websocket.lock().await.remove_topics(topics).await?;

                        // Remove channels from inventory
                        for channel_id in &to_remove_channels {
                            if let Some(channel_arc) = client.channels.remove(channel_id) {
                                let channel_lock = channel_arc.lock().await;
                                // Call remove() to cancel pending tasks (Python: channel.py:390)
                                // We can't call remove(self) since we only have a lock, not ownership
                                // For now, just abort the pending task if it exists
                                if let Some(handle) = &channel_lock.pending_stream_up {
                                    handle.abort();
                                }
                                debug!("Removed channel {} ({})", channel_lock.name(), channel_lock.id);
                            }
                        }
                        
                        debug!("Removed {} channels", to_remove_channels.len());
                    }
                    
                    if !client.wanted_games.is_empty() {
                        client.change_state(State::ChannelsFetch);
                    } else {
                        // With no games available, switch to IDLE after cleanup
                        client.print("No campaigns available");
                        client.change_state(State::Idle);
                    }
                }
                State::ChannelsFetch => {
                    info!("State: ChannelsFetch");
                    
                    if client.wanted_games.is_empty() {
                        info!("No wanted games, skipping channel fetch");
                        client.change_state(State::Idle);
                        continue;
                    }
                    
                    info!("Wanted games: {:?}", client.wanted_games.iter().map(|g| &g.name).collect::<Vec<_>>());
                    
                    let mut new_channels: Vec<_> = client.channels.values().cloned().collect();
                    let check = client.settings.read().available_drops_check();
                    let transport = client.gql_transport().await?;

                    // Split campaigns into ACL-based and no-ACL games
                    let mut no_acl_games: Vec<crate::utils::Game> = Vec::new();
                    let mut acl_channels_json: Vec<serde_json::Value> = Vec::new();
                    
                    // Calculate next_hour for can_earn_within check
                    let next_hour = chrono::Utc::now() + chrono::Duration::hours(1);
                    
                    for campaign in &client.inventory {
                        // Python compares by game id here (twitch.py:759
                        // `game not in self.wanted_games`); `game.name` is used
                        // only for the separate exclude/priority list lookups.
                        let is_wanted = client.wanted_games.contains(&campaign.game);

                        if !is_wanted {
                            continue;
                        }
                        
                        // Check if campaign can earn within next_hour
                        if !Self::campaign_can_earn_within(campaign, next_hour) {
                            continue;
                        }
                        
                        // ACL channels: check if campaign has allowed_channels
                        if !campaign.allowed_channels.is_empty() {
                            // Channel::from_acl expects `name` (login) per reference_app/channel.py:191-198
                            for ch in &campaign.allowed_channels {
                                acl_channels_json.push(serde_json::json!({
                                    "id": ch.id,
                                    "name": ch.login,
                                    "displayName": ch.display_name,
                                    "acl_based": true,
                                }));
                            }
                        } else {
                            // No ACL, add the game to no_acl list
                            if !no_acl_games.contains(&campaign.game) {
                                no_acl_games.push(campaign.game.clone());
                            }
                        }
                    }
                    
                    info!("Found {} ACL channels and {} no-ACL games", acl_channels_json.len(), no_acl_games.len());
                    
                    drop(client);

                    // Remove ACL channels that already exist in new_channels
                    let mut existing_ids: std::collections::HashSet<i64> = std::collections::HashSet::new();
                    for ch in new_channels.iter() {
                        let ch_lock = ch.lock().await;
                        existing_ids.insert(ch_lock.id);
                    }
                    
                    acl_channels_json.retain(|ch| {
                        let id = ch.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
                        !existing_ids.contains(&id)
                    });
                    
                    // Trim ACL channels to MAX_CHANNELS before bulk_check_online to reduce cost
                    // Mirrors Python's trimming at twitch.py:853-854, but applied earlier to avoid
                    // checking online status for channels that will be discarded after sorting.
                    let max_channels = crate::constants::MAX_CHANNELS;
                    if acl_channels_json.len() > max_channels {
                        info!("Trimming ACL channels from {} to MAX_CHANNELS ({})", acl_channels_json.len(), max_channels);
                        acl_channels_json.truncate(max_channels);
                    }
                    
                    let discover = async {
                        if !acl_channels_json.is_empty() {
                            let mut channels = Vec::new();
                            for data in acl_channels_json {
                                match Channel::from_acl(twitch.clone(), &data) {
                                    Ok(ch) => channels.push(Arc::new(tokio::sync::Mutex::new(ch))),
                                    Err(err) => warn!("Failed to create ACL channel: {err}"),
                                }
                            }
                            transport.bulk_check_online(twitch, &mut channels, check).await?;
                            new_channels.extend(channels);
                        }
                        for game in &no_acl_games {
                            match transport.get_live_streams(twitch, game, 20, true).await {
                                Ok(streams) => new_channels.extend(streams),
                                Err(err) => warn!("Failed to fetch live streams: {err}"),
                            }
                        }
                        Ok::<_, anyhow::Error>(())
                    };
                    tokio::select! {
                        biased;
                        _ = changed => continue,
                        result = discover => result?,
                    }
                    let mut client = twitch.lock().await;
                    if client.state() != current_state {
                        continue;
                    }

                    // Sort channels: by viewers (desc), then ACL-based (desc), then priority.
                    // Mirrors Python (twitch.py:845-849): three sequential stable sorts.
                    // NOTE: Viewers sort also ensures ONLINE channels are sorted to the top.
                    // We extract sort keys first (locking one channel at a time via .await)
                    // to avoid the blocking_lock deadlock of a two-lock comparator.
                    info!("Sorting {} channels before sort", new_channels.len());
                    let mut sort_keys: Vec<(i64, bool, i64)> = Vec::with_capacity(new_channels.len());
                    for ch in new_channels.iter() {
                        let guard = ch.lock().await;
                        let viewers = Self::viewers_key(&guard);
                        let acl_based = guard.acl_based;
                        let priority = client.get_priority(&guard);
                        sort_keys.push((viewers, acl_based, priority));
                    }

                    // Build an index permutation and apply the three sequential stable sorts.
                    let mut order: Vec<usize> = (0..new_channels.len()).collect();
                    // 1) viewers descending
                    order.sort_by(|&i, &j| sort_keys[j].0.cmp(&sort_keys[i].0));
                    // 2) acl_based descending (true first), stable
                    order.sort_by(|&i, &j| sort_keys[j].1.cmp(&sort_keys[i].1));
                    // 3) priority ascending, stable
                    order.sort_by(|&i, &j| sort_keys[i].2.cmp(&sort_keys[j].2));

                    let sorted_channels: Vec<Arc<tokio::sync::Mutex<crate::core::channel::Channel>>> =
                        order.iter().map(|&i| Arc::clone(&new_channels[i])).collect();
                    new_channels = sorted_channels;
                    
                    // Trim to MAX_CHANNELS
                    let max_channels = crate::constants::MAX_CHANNELS;
                    if new_channels.len() > max_channels {
                        info!("Trimming channels from {} to MAX_CHANNELS ({})", new_channels.len(), max_channels);
                        new_channels.truncate(max_channels);
                    }
                    
                    client.channels.clear();
                    for channel in &new_channels {
                        let channel_lock = channel.lock().await;
                        client.channels.insert(channel_lock.id, Arc::clone(channel));
                    }
                    
                    info!("Stored {} channels", client.channels.len());

                    {
                        let mut online_count = 0usize;
                        let mut drops_count = 0usize;
                        let mut watchable_count = 0usize;
                        for ch in client.channels.values() {
                            let guard = ch.lock().await;
                            if guard.online() { online_count += 1; }
                            if guard.drops_enabled() { drops_count += 1; }
                            if client.can_watch(&guard) { watchable_count += 1; }
                        }
                        info!("Channel diagnostics: {} online, {} drops_enabled, {} watchable", online_count, drops_count, watchable_count);
                    }
                    
                    {
                        let mut pool = client.websocket.lock().await;
                        let removed = existing_ids.into_iter()
                            .filter(|id| !client.channels.contains_key(id))
                            .flat_map(WebsocketTopic::for_channel)
                            .map(|topic| topic.to_string())
                            .collect();
                        pool.remove_topics(removed).await?;
                        let topics = client.channels.keys().copied()
                            .flat_map(WebsocketTopic::for_channel)
                            .collect();
                        pool.add_topics(topics)?;
                    }

                    // Relink watching channel after cleanup, or stop watching if it no longer qualifies
                    let watching_id = *client.watching_channel.read();
                    if let Some(old_id) = watching_id {
                        if let Some(new_watching) = client.channels.get(&old_id) {
                            let new_watching_lock = new_watching.lock().await;
                            if client.can_watch(&new_watching_lock) {
                                // Update the watching channel to point to the new object
                                let mut watching_guard = client.watching_channel.write();
                                *watching_guard = Some(old_id);
                                info!("Relinked watching channel: {}", new_watching_lock.name());
                            } else {
                                // We've removed a channel we were watching
                                client.stop_watching();
                                info!("Stopped watching channel {} (no longer qualifies)", old_id);
                            }
                        } else {
                            // Channel was removed
                            client.stop_watching();
                            info!("Stopped watching channel {} (removed)", old_id);
                        }
                    }
                    
                    // Pre-display the active drop with a subtracted minute
                    // Find first channel we can watch and display its active campaign's first drop
                    for channel in client.channels.values() {
                        let channel_lock = channel.lock().await;
                        if client.can_watch(&channel_lock) {
                            if let Some(active_campaign) = client.get_active_campaign(Some(&channel_lock)) {
                                // Extract the first drop from the campaign
                                let mut drops: Vec<_> = active_campaign.drops().collect();
                                drops.sort_by_key(|d| d.base.starts_at);
                                if let Some(first_drop) = drops.first() {
                                    // Display the drop ID and required minutes
                                    debug!(
                                        "Active campaign {} first drop: {} ({} minutes)",
                                        active_campaign.id,
                                        first_drop.base.id,
                                        first_drop.required_minutes
                                    );
                                }
                            }
                            break;
                        }
                    }
                    
                    info!("Finished ChannelsFetch processing: {} channels stored, transitioning to ChannelSwitch", client.channels.len());
                    client.change_state(State::ChannelSwitch);
                }
            }
        }
    }

    async fn switch_channel(twitch: &Arc<tokio::sync::Mutex<Self>>) -> State {
        let channels = twitch.lock().await.channels.clone();
        let mut candidates = Vec::with_capacity(channels.len());
        for channel in channels.values() {
            candidates.push(channel.lock().await.clone());
        }

        let (channel, user_id) = {
            let client = twitch.lock().await;
            let current = *client.watching_channel.read();
            let watching = candidates.iter().find(|c| Some(c.id) == current);
            let candidate = candidates
                .iter()
                .filter(|c| Some(c.id) != current && client.should_switch(c, watching))
                .min_by_key(|c| client.get_priority(c));
            let Some(channel) = candidate else {
                if let Some(channel) = watching.filter(|c| client.can_watch(c)) {
                    info!("Continuing to watch {}", channel.name());
                    return State::Restart;
                }
                client.print("No channels available");
                return State::Idle;
            };
            client.set_watching(channel.id, Some(channel.name()));
            let user_id = client.auth_state.read().user_id.unwrap_or(0);
            (channel, user_id)
        };

        if let Some(stream) = &channel.stream {
            let payload = stream.read().gql_payload(user_id);
            match payload {
                Ok(payload) => {
                    let op = GQLOperation::from_gql_query(&payload);
                    if let Err(e) = Self::shared_gql_request(twitch, vec![op]).await {
                        warn!("Failed to send watch payload to {}: {}", channel.name(), e);
                    }
                }
                Err(e) => warn!(
                    "Failed to create watch payload for {}: {}",
                    channel.name(),
                    e
                ),
            }
        }
        State::Restart
    }

    async fn watch_target(
        twitch: &Arc<tokio::sync::Mutex<Self>>,
    ) -> Option<(i64, Arc<tokio::sync::Mutex<Channel>>)> {
        let (channels, settings, progress) = {
            let client = twitch.lock().await;
            if let Some(id) = *client.watching_channel.read() {
                if let Some(channel) = client.channels.get(&id) {
                    return Some((id, Arc::clone(channel)));
                }
            }
            let settings = client.settings.read();
            let priority = (
                settings.exclude().clone(),
                settings.priority().to_vec(),
                settings.priority_mode(),
            );
            let progress = client.drop_progress.read().clone();
            (client.channels.clone(), priority, progress)
        };
        let (exclude, priority, mode) = settings;
        let mut best = None;
        let mut best_priority = f64::MIN;
        for (id, channel) in channels {
            if let Some((_, score)) =
                Channel::get_watch_priority(id, &channel, &progress, &exclude, &priority, mode)
                    .await
            {
                if score > best_priority {
                    best_priority = score;
                    best = Some((id, channel));
                }
            }
        }
        best
    }

    async fn watch_loop(twitch: &Arc<tokio::sync::Mutex<Self>>) {
        let Some((channel_id, channel_arc)) = Self::watch_target(twitch).await else {
            info!("No online channels to watch");
            return;
        };
        let timer = {
            let client = twitch.lock().await;
            client.set_watching(channel_id, None);
            Arc::clone(&client.watch_timer)
        };
        let interval = Duration::from_secs(crate::constants::WATCH_INTERVAL_SECONDS);
        loop {
            let mut channel = channel_arc.lock().await.clone();
            if !channel.online() {
                return;
            }
            let last_sent = std::time::Instant::now();
            if !channel.send_watch().await {
                warn!("Watch request failed for channel: {}", channel.name());
            }
            timer.write().start_minute();
            tokio::time::sleep(Duration::from_secs(15).saturating_sub(last_sent.elapsed())).await;
            if timer.read().minute_almost_done() {
                Self::refresh_watch_progress(twitch, channel_id, &channel_arc).await;
            }
            tokio::time::sleep(interval.saturating_sub(last_sent.elapsed())).await;
        }
    }

    async fn refresh_watch_progress(
        twitch: &Arc<tokio::sync::Mutex<Self>>,
        channel_id: i64,
        channel_arc: &Arc<tokio::sync::Mutex<Channel>>,
    ) {
        // Solution 1: query GQL for the currently mined drop
        let (current_drop_query, revision) = {
            let client = twitch.lock().await;
            (
                client.gql_queries["CurrentDrop"].clone(),
                client.progress_revision,
            )
        };
        let current_drop_op =
            GQLOperation::from_persisted(&current_drop_query).with_variables(serde_json::json!({
                "channelID": channel_id.to_string()
            }));

        let drop_data = match Self::shared_gql_request(twitch, vec![current_drop_op]).await {
            Ok(context) => context
                .get("data")
                .and_then(|d| d.get("currentUser"))
                .and_then(|u| u.get("dropCurrentSession"))
                .cloned(),
            Err(e) => {
                debug!("Failed to query current drop: {}", e);
                None
            }
        };

        let channel = channel_arc.lock().await.clone();
        let mut client = twitch.lock().await;
        if client.progress_revision == revision && client.still_watching(channel_id, channel_arc) {
            client.apply_watch_progress(&channel, drop_data);
        }
    }

    fn still_watching(&self, id: i64, channel: &Arc<tokio::sync::Mutex<Channel>>) -> bool {
        *self.watching_channel.read() == Some(id)
            && self
                .channels
                .get(&id)
                .is_some_and(|current| Arc::ptr_eq(current, channel))
    }

    fn sync_campaign(&mut self, index: usize) {
        let campaign = &self.inventory[index];
        self.progress_revision += 1;
        self.campaigns.insert(campaign.id.clone(), campaign.clone());
        let mut progress = self.drop_progress.write();
        for (id, drop) in &campaign.timed_drops {
            self.drops.insert(id.clone(), drop.clone());
            if let Some(entry) = progress.get_mut(id) {
                entry.current_minutes = i64::from(drop.real_current_minutes);
                entry.required_minutes = i64::from(drop.required_minutes);
            }
        }
    }

    fn prepare_claim(&mut self, drop_id: &str, event_instance: Option<&str>) -> Option<PendingClaim> {
        let (index, campaign) = self.inventory.iter_mut().enumerate()
            .find(|(_, campaign)| campaign.timed_drops.contains_key(drop_id))?;
        let drop = campaign.timed_drops.get_mut(drop_id)?;
        let instance = event_instance.or(drop.base.claim_id.as_deref())?;
        if instance.is_empty() || drop.base.is_claimed
            || self.pending_claims.lock().contains(drop_id)
            || self.attempted_instances.contains(instance)
        {
            return None;
        }
        let instance = instance.to_owned();
        let campaign_id = campaign.id.clone();
        if event_instance.is_some() {
            drop.base.update_claim(instance.clone());
        }
        let eligible = drop.base.can_claim(campaign.ends_at);
        if event_instance.is_some() {
            self.sync_campaign(index);
        }
        if !eligible {
            return None;
        }
        self.attempted_instances.insert(instance.clone());
        self.pending_claims.lock().insert(drop_id.to_owned());
        Some(PendingClaim {
            pending: self.pending_claims.clone(),
            drop_id: drop_id.to_owned(),
            instance,
            campaign_id,
        })
    }

    async fn claim_drop(
        twitch: &Arc<tokio::sync::Mutex<Self>>,
        drop_id: &str,
        event_instance: Option<&str>,
    ) -> Option<String> {
        let claim = twitch.lock().await.prepare_claim(drop_id, event_instance)?;
        match crate::core::inventory::BaseDrop::claim_instance(twitch, &claim.instance).await {
            Ok(true) => {
                let mut client = twitch.lock().await;
                let index = client.inventory.iter().position(|c| c.id == claim.campaign_id)?;
                let drop = client.inventory[index].timed_drops.get_mut(drop_id)?;
                if drop.base.claim_id.as_deref().is_some_and(|id| id != claim.instance) {
                    return None;
                }
                drop.base.update_claim(claim.instance.clone());
                drop.base.is_claimed = true;
                drop.real_current_minutes = drop.required_minutes;
                drop.reset_extra_minutes();
                client.sync_campaign(index);
                info!("Drop claim confirmed");
            }
            Ok(false) => warn!("Drop claim was not confirmed"),
            Err(err) => warn!("Drop claim failed: {err}"),
        }
        Some(claim.campaign_id.clone())
    }

    fn record_progress(
        &mut self,
        channel: &Channel,
        drop_id: &str,
        minutes: i64,
    ) -> ProgressUpdate {
        let Some((index, campaign)) = self
            .inventory
            .iter_mut()
            .enumerate()
            .find(|(_, campaign)| campaign.timed_drops.contains_key(drop_id))
        else {
            return ProgressUpdate::Ignored;
        };
        let drop = &campaign.timed_drops[drop_id];
        if !campaign.base_can_earn(Some(channel)) || !drop.can_earn(&campaign.timed_drops) {
            return ProgressUpdate::Ignored;
        }
        let required = drop.required_minutes;
        let minutes = minutes.clamp(0, i64::from(required)) as i32;
        let delta = minutes - drop.real_current_minutes;
        campaign.update_real_minutes(delta);
        let progress = DropProgress::new(
            drop_id.to_owned(),
            channel.id,
            i64::from(minutes),
            i64::from(required),
        );
        let previous = self
            .drop_progress
            .write()
            .insert(drop_id.to_owned(), progress);
        self.sync_campaign(index);

        {
            let mut timer = self.watch_timer.write();
            timer.stop_minute();
            timer.start_minute();
        }
        info!(
            "Drop progress: {minutes}/{required} minutes for drop {drop_id} (channel {})",
            channel.id
        );
        if minutes == required && !previous.is_some_and(|entry| entry.is_complete()) {
            ProgressUpdate::Completed
        } else {
            ProgressUpdate::Recorded
        }
    }

    fn apply_watch_progress(&mut self, channel: &Channel, drop_data: Option<serde_json::Value>) {
        if let Some(data) = drop_data {
            if let (Some(id), Some(minutes)) = (
                data["dropID"].as_str(),
                data["currentMinutesWatched"].as_i64(),
            ) {
                match self.record_progress(channel, id, minutes) {
                    ProgressUpdate::Ignored => debug!(
                        "Ignoring unrelated CurrentDrop {id} on channel {}",
                        channel.id
                    ),
                    _ => return,
                }
            }
        }

        let Some(active) = self.get_active_campaign(Some(channel)) else {
            debug!("No active drop could be determined");
            return;
        };
        if let Some(index) = self
            .inventory
            .iter()
            .position(|campaign| campaign.id == active.id)
        {
            let capped = self.inventory[index].bump_minutes(&active.timed_drops);
            self.sync_campaign(index);
            if capped {
                warn!(
                    "Reached the extra minutes limit for {} ({})",
                    active.name, active.game.name
                );
                self.change_state(State::ChannelSwitch);
            }
        }
    }

    /// Process websocket message for stream state changes.
    /// Mirrors Python's process_stream_state (twitch.py:1129-1153).
    pub async fn process_stream_state(
        twitch: &Arc<tokio::sync::Mutex<TwitchClient>>,
        channel_id: i64,
        message: &serde_json::Value,
    ) -> Result<()> {
        let msg_type = message.get("type").and_then(|v| v.as_str()).unwrap_or("");

        let channel_arc = {
            let client = twitch.lock().await;
            match client.channels.get(&channel_id) {
                Some(arc) => arc.clone(),
                None => {
                    error!("Stream state change for a non-existing channel: {}", channel_id);
                    return Ok(());
                }
            }
        };

        match msg_type {
            "viewcount" => {
                let mut channel = channel_arc.lock().await;
                if !channel.online() {
                    // if it's not online for some reason, set it so
                    channel.check_online(twitch);
                } else {
                    let viewers = message.get("viewers").and_then(|v| v.as_i64()).unwrap_or(0);
                    channel.set_viewers(viewers);
                    debug!("{} viewers: {}", channel.name(), viewers);
                }
            }
            "stream-down" => {
                let (channel, before) = {
                    let mut channel = channel_arc.lock().await;
                    channel.cancel_pending_stream_up();
                    let before = channel.stream.take();
                    (channel.clone(), before)
                };
                if before.is_some() {
                    Self::on_channel_update(twitch, &channel, before, None).await;
                }
            }
            "stream-up" => {
                let mut channel = channel_arc.lock().await;
                channel.check_online(twitch);
            }
            "commercial" => {
                // skip these
            }
            other => {
                warn!("Unknown stream state: {}", other);
            }
        }

        Ok(())
    }

    /// Process websocket message for broadcast settings updates (title, game, tags).
    /// Mirrors Python's process_stream_update (twitch.py:1155-1180).
    pub async fn process_stream_update(
        twitch: &Arc<tokio::sync::Mutex<TwitchClient>>,
        channel_id: i64,
        message: &serde_json::Value,
    ) -> Result<()> {
        let channel_arc = {
            let client = twitch.lock().await;
            match client.channels.get(&channel_id) {
                Some(arc) => arc.clone(),
                None => {
                    error!("Broadcast settings update for a non-existing channel: {}", channel_id);
                    return Ok(());
                }
            }
        };

        let old_game = message.get("old_game").and_then(|v| v.as_str()).unwrap_or("");
        let new_game = message.get("game").and_then(|v| v.as_str()).unwrap_or("");
        let game_change = if old_game != new_game {
            format!(", game changed: {} -> {}", old_game, new_game)
        } else {
            String::new()
        };

        let name = channel_arc.lock().await.name().to_string();
        info!("Channel update from websocket: {}{}", name, game_change);

        // There's no information about channel tags here, but this event is
        // triggered when the tags change. Use check_online to introduce a delay,
        // allowing multiple title and tag changes before we update. This
        // eventually calls on_channel_update.
        let mut channel = channel_arc.lock().await;
        channel.check_online(twitch);

        Ok(())
    }

    /// Process websocket message for drop progress and claims.
    /// Takes the client `Arc` and acquires the twitch lock in tight scopes,
    /// releasing it before any channel lock so the lock order is always
    /// Channel -> Twitch (matching the watch loop) and never inverting with the
    /// websocket handler. Mirrors Python's process_drops (twitch.py:1239).
    pub async fn process_drops(
        twitch: &Arc<tokio::sync::Mutex<TwitchClient>>,
        _user_id: i64,
        message: &serde_json::Value,
    ) -> Result<()> {
        let msg_type = message.get("type").and_then(|v| v.as_str()).unwrap_or("");

        if msg_type != "drop-progress" && msg_type != "drop-claim" {
            return Ok(());
        }

        let data = &message["data"];
        let Some(drop_id) = data["drop_id"].as_str().filter(|id| !id.is_empty()) else {
            return Ok(());
        };

        if msg_type == "drop-claim" {
            let Some(instance) = data["drop_instance_id"]
                .as_str()
                .filter(|id| !id.is_empty())
            else {
                return Ok(());
            };
            let Some(campaign_id) = Self::claim_drop(twitch, drop_id, Some(instance)).await else {
                return Ok(());
            };

            // Re-fetch current drop via GQL to check if next drop is available
            // Python waits 4 seconds before starting the loop
            tokio::time::sleep(Duration::from_secs(4)).await;

            // Get the channel we're watching (watching_channel is an inner lock,
            // independent of the twitch mutex).
            let watching_channel_id = {
                let client = twitch.lock().await;
                let watching = client.watching_channel.read();
                *watching
            };

            if let Some(channel_id) = watching_channel_id {
                let mut attempts = 0;
                let max_attempts = 8;

                while attempts < max_attempts {
                    attempts += 1;

                    // Build the operation under a short twitch lock, then release
                    // it before the (awaited) gql_request.
                    let current_drop_op = {
                        let client = twitch.lock().await;
                        let current_drop_query = &client.gql_queries["CurrentDrop"];
                        GQLOperation::new(
                            &current_drop_query.operation_name,
                            ""
                        ).with_query_hash(&current_drop_query.sha256)
                        .with_variables(serde_json::json!({
                            "channelID": channel_id.to_string()
                        }))
                    };

                    let response = Self::shared_gql_request(twitch, vec![current_drop_op]).await?;

                    if let Some(current_drop) = response.get("data").and_then(|d| d.get("currentUser"))
                        .and_then(|u| u.get("dropCurrentSession")) {
                        // Check if the drop ID changed (new drop available)
                        let new_drop_id = current_drop.get("dropID").and_then(|v| v.as_str()).unwrap_or("");
                        if new_drop_id != drop_id {
                            info!("Found next drop after {} attempts", attempts);
                            break;
                        }
                    }

                    // Wait 2 seconds before next attempt (Python uses 2s, not 4s)
                    if attempts < max_attempts {
                        tokio::time::sleep(Duration::from_secs(2)).await;
                    }
                }

                if attempts >= max_attempts {
                    info!("No more drops available after {} attempts", max_attempts);
                }
            }

            // Check if the campaign we just claimed from can still earn on this channel
            // Python: if campaign.can_earn(watching_channel) → restart_watching, else → INVENTORY_FETCH
            let watching_channel_id = {
                let client = twitch.lock().await;
                let watching = client.watching_channel.read();
                *watching
            };

            if let Some(channel_id) = watching_channel_id {
                // Clone the channel Arc under a short twitch lock, then release
                // the twitch lock before taking the channel lock (Channel -> Twitch).
                let channel_arc = {
                    let client = twitch.lock().await;
                    client.channels.get(&channel_id).cloned()
                };

                if let Some(channel_arc) = channel_arc {
                    let channel = channel_arc.lock().await.clone();

                    // Find the campaign we just claimed from and check if it can still earn
                    let can_earn = {
                        let client = twitch.lock().await;
                        client.inventory.iter()
                            .find(|c| c.id == campaign_id)
                            .map(|c| c.can_earn_channel(&channel, false))
                            .unwrap_or(false)
                    };

                    if can_earn {
                        debug!("Can still earn on channel {}, restarting watching", channel_id);
                        twitch.lock().await.restart_watching();
                    } else {
                        debug!("Cannot earn on channel {} anymore, refetching inventory", channel_id);
                        twitch.lock().await.change_state(crate::constants::State::InventoryFetch);
                    }
                } else {
                    // Channel no longer exists, refetch inventory
                    debug!("Watching channel {} no longer exists, refetching inventory", channel_id);
                    twitch.lock().await.change_state(crate::constants::State::InventoryFetch);
                }
            } else {
                // Not watching any channel, refetch inventory
                debug!("Not watching any channel after drop claim, refetching inventory");
                twitch.lock().await.change_state(crate::constants::State::InventoryFetch);
            }

        } else {
            let Some(minutes) = data["current_progress_min"].as_i64() else {
                return Ok(());
            };
            let channel = {
                let client = twitch.lock().await;
                let id = *client.watching_channel.read();
                id.and_then(|id| client.channels.get(&id).cloned())
            };
            let Some(channel) = channel else {
                return Ok(());
            };
            let snapshot = channel.lock().await.clone();
            let mut client = twitch.lock().await;
            if !client.still_watching(snapshot.id, &channel) {
                return Ok(());
            }
            if let ProgressUpdate::Completed = client.record_progress(&snapshot, drop_id, minutes) {
                info!("Drop {drop_id} completed on channel {}", snapshot.id);
                client.stop_watching();
                client.change_state(State::Restart);
            }
        }
        Ok(())
    }

    pub(super) async fn process_notifications(
        twitch: &Arc<tokio::sync::Mutex<Self>>,
        message: &serde_json::Value,
    ) -> Result<()> {
        let notification = &message["data"]["notification"];
        if message["type"] != "create-notification" || !matches!(
            notification["type"].as_str(),
            Some("user_drop_reward_reminder_notification" | "quests_viewer_reward_campaign_earned_emote")
        ) {
            return Ok(());
        }
        let Some(id) = notification["id"].as_str().filter(|id| !id.is_empty()) else {
            return Ok(());
        };
        let operation = {
            let client = twitch.lock().await;
            client.change_state(State::InventoryFetch);
            GQLOperation::from_persisted(&client.gql_queries["NotificationsDelete"])
                .with_variables(serde_json::json!({"input": {"id": id}}))
        };
        Self::shared_gql_request(twitch, vec![operation]).await?;
        Ok(())
    }

    /// Shutdown and cleanup
    pub async fn shutdown(&mut self) -> Result<()> {
        info!("Shutting down Twitch client");
        self.websocket.lock().await.stop(true).await?;

        // Save cookies from tracking store
        let cookie_storage = crate::core::cookies::CookieStorage::new(self.cookies_path.clone());
        match cookie_storage.save_from_tracking_store(&self.cookie_store) {
            Ok(()) => {
                info!("Saved cookies to {:?}", self.cookies_path);
            }
            Err(e) => {
                warn!("Failed to save cookies: {}", e);
            }
        }

        // Clear session
        self.session = None;

        // Clear auth state
        self.auth_state.write().clear();

        Ok(())
    }
}

impl Clone for AuthState {
    fn clone(&self) -> Self {
        Self {
            user_id: self.user_id,
            device_id: self.device_id.clone(),
            session_id: self.session_id.clone(),
            access_token: self.access_token.clone(),
            client_version: self.client_version.clone(),
            logged_in: self.logged_in.clone(),
        }
    }
}
/// Render a `drops_enabled` flag the way `on_channel_update` does in Python.
fn drops_flag(enabled: bool) -> &'static str {
    if enabled { "✔" } else { "❌" }
}

#[cfg(test)]
mod watch_tests {
    use super::*;
    use crate::constants::PriorityMode;
    use crate::core::channel::Stream;
    use crate::settings::Settings;
    use tokio::sync::Mutex;
    use tokio::time::timeout;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn client(state: State) -> Arc<Mutex<TwitchClient>> {
        let mut settings = Settings::load();
        settings.set_exclude(Default::default());
        settings.set_priority_mode(PriorityMode::EndingSoonest);
        let client = TwitchClient::new("cookies-test-unused".into(), settings);
        client.change_state(state);
        Arc::new(Mutex::new(client))
    }

    #[tokio::test]
    async fn websocket_topics_follow_channel_limit() {
        use crate::constants::MAX_CHANNELS;

        let twitch = client(State::ChannelsFetch);
        let mut client = twitch.lock().await;
        client.wanted_games.push(crate::utils::Game {
            id: 1,
            name: "test".into(),
            slug: None,
        });
        for id in 0..=MAX_CHANNELS as i64 {
            let ch = Channel::new(twitch.clone(), id, format!("ch{id}"), None, id != 0);
            client.channels.insert(id, Arc::new(Mutex::new(ch)));
        }
        let stale = WebsocketTopic::Channel {
            topic_type: "StreamState".into(),
            channel_id: 0,
        };
        client.websocket.lock().await
            .add_topics([stale.clone()].into())
            .unwrap();
        drop(client);
        TwitchClient::advance_to_wait(&twitch).await.unwrap();
        let client = twitch.lock().await;
        assert_eq!(client.channels.len(), MAX_CHANNELS);
        assert!(!client.channels.contains_key(&0));
        let pool = client.websocket.lock().await;
        let key = stale.to_string();
        assert!(pool.websockets.iter().all(|ws| !ws.topics.contains_key(&key)));
        let total: usize = pool.websockets.iter().map(|ws| ws.topics.len()).sum();
        assert_eq!(total, MAX_CHANNELS * 2);
    }

    #[tokio::test]
    async fn idle_allows_client_to_close() {
        let twitch = client(State::Idle);
        let close = async {
            tokio::task::yield_now().await;
            twitch.lock().await.close();
        };
        timeout(Duration::from_secs(2), async {
            let (result, ()) = tokio::join!(TwitchClient::run_states(&twitch), close);
            result.unwrap();
        })
        .await
        .expect("idle held the client while waiting to be woken");
    }

    #[tokio::test]
    async fn switch_can_revisit_the_current_channel() {
        let twitch = client(State::ChannelSwitch);
        let channel = Channel::new(Arc::clone(&twitch), 1, "offline".into(), None, false);
        let changed = {
            let mut client = twitch.lock().await;
            client.channels.insert(1, Arc::new(Mutex::new(channel)));
            *client.watching_channel.write() = Some(1);
            Arc::clone(&client.state_change)
        };
        let idle = changed.notified();
        let close = async {
            idle.await;
            let client = twitch.lock().await;
            assert_eq!(client.state(), State::Idle);
            assert_eq!(*client.watching_channel.read(), None);
            client.close();
        };
        timeout(Duration::from_secs(2), async {
            let (result, ()) = tokio::join!(TwitchClient::run_states(&twitch), close);
            result.unwrap();
        })
        .await
        .expect("channel switch locked the watched channel twice");
    }

    #[tokio::test]
    async fn switching_releases_client_before_waiting_for_busy_channel() {
        let twitch = client(State::ChannelSwitch);
        let channel = Arc::new(Mutex::new(Channel::new(
            Arc::clone(&twitch),
            1,
            "busy".into(),
            None,
            false,
        )));
        twitch.lock().await.channels.insert(1, Arc::clone(&channel));
        let busy = channel.lock().await;
        let update = async {
            tokio::task::yield_now().await;
            twitch.lock().await.close();
            drop(busy);
        };
        timeout(Duration::from_secs(2), async {
            let (result, ()) = tokio::join!(TwitchClient::run_states(&twitch), update);
            result.unwrap();
        })
        .await
        .expect("switch held the client while a channel update needed it");
    }

    #[tokio::test]
    async fn watch_allows_updates_and_exit_during_chunk_request() {
        watch_with_delayed_chunk(false).await;
    }

    #[tokio::test]
    async fn watch_resumes_the_selected_channel_after_wakeup() {
        watch_with_delayed_chunk(true).await;
    }

    async fn watch_with_delayed_chunk(selected: bool) {
        let server = MockServer::start().await;
        let head = Arc::new(Notify::new());
        let received = Arc::clone(&head);
        Mock::given(method("GET"))
            .and(path("/playlist"))
            .respond_with(
                ResponseTemplate::new(200).set_body_string(format!("{}/chunk", server.uri())),
            )
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("HEAD"))
            .and(path("/chunk"))
            .respond_with(move |_: &wiremock::Request| {
                received.notify_one();
                ResponseTemplate::new(200).set_delay(Duration::from_secs(10))
            })
            .expect(1)
            .mount(&server)
            .await;

        let twitch = client(State::Restart);
        let mut channel = Channel::new(Arc::clone(&twitch), 1, "online".into(), None, false);
        let mut stream = Stream::new(
            Arc::new(RwLock::new(channel.clone())),
            1,
            None,
            1,
            "test".into(),
            true,
        );
        stream.stream_url = Some(format!("{}/playlist", server.uri()));
        channel.set_stream(stream);
        let channel = Arc::new(Mutex::new(channel));
        twitch.lock().await.channels.insert(1, Arc::clone(&channel));
        if selected {
            let client = twitch.lock().await;
            client
                .settings
                .write()
                .set_priority_mode(PriorityMode::PriorityOnly);
            client.settings.write().set_priority(vec!["Game 1".into()]);
            client.set_watching(1, None);
        }

        let close = async {
            head.notified().await;
            let client = twitch.lock().await;
            assert_eq!(*client.watching_channel.read(), Some(1));
            assert!(channel.try_lock().is_ok());
            client.close();
        };
        timeout(Duration::from_secs(2), async {
            let (result, ()) = tokio::join!(TwitchClient::run_states(&twitch), close);
            result.unwrap();
        })
        .await
        .expect("watch held the client or channel across a request");
        assert_eq!(twitch.lock().await.state(), State::Exit);
    }

    #[tokio::test]
    async fn maintenance_releases_client_while_sleeping() {
        let twitch = client(State::Idle);
        let task = {
            let mut client = twitch.lock().await;
            client.set_self_arc(Arc::clone(&twitch)).await;
            client.start_maintenance_task().await;
            client.mnt_task.take().unwrap()
        };
        tokio::task::yield_now().await;
        let available = twitch.try_lock().is_ok();
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        let client = twitch.lock().await;
        client.self_arc.write().await.take();
        assert!(available, "maintenance kept the client locked during sleep");
    }
}

#[cfg(test)]
pub(super) mod drop_tests;

#[cfg(test)]
mod gql_tests;
