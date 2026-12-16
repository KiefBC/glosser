use anyhow::{Context, Result};
use parking_lot::RwLock;
use reqwest::{Client, cookie::Jar, StatusCode};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use tokio::sync::Notify;
use tracing::{debug, error, info, warn};

use crate::constants::{ClientInfo, client_type, GQLPersistedQuery, State, gql_queries};
use crate::core::channel::Channel;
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

        info!("Received token: {}...", &token.chars().take(20).collect::<String>());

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
        self.variables = Some(variables);
        self
    }

    pub fn to_json(&self) -> serde_json::Value {
        let mut obj = serde_json::json!({
            "operationName": self.operation_name,
            "query": self.query,
        });

        if let Some(ref vars) = self.variables {
            obj["variables"] = vars.clone();
        }

        if let Some(ref ext) = self.extensions {
            obj["extensions"] = ext.clone();
        }

        obj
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
    pub drop_progress: Arc<RwLock<HashMap<String, crate::core::channel::DropProgress>>>,
    pub cookie_store: Arc<crate::core::cookies::TrackingCookieStore>,
    pub settings: Arc<RwLock<crate::settings::Settings>>,
}

impl TwitchClient {
    pub fn new(cookies_path: PathBuf, settings: crate::settings::Settings) -> Self {
        Self {
            state: Arc::new(RwLock::new(State::Idle)),
            state_change: Arc::new(Notify::new()),
            client_type: client_type::android_app(),
            session: None,
            auth_state: Arc::new(RwLock::new(AuthState::new())),
            gql_limiter: Arc::new(RateLimiter::new(5, 1)),
            gql_queries: gql_queries(),
            cookies_path,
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
            websocket: Arc::new(tokio::sync::Mutex::new(
                crate::core::websocket::WebsocketPool::new(),
            )),
            self_arc: Arc::new(tokio::sync::RwLock::new(None)),
            drop_progress: Arc::new(RwLock::new(HashMap::new())),
            cookie_store: Arc::new(crate::core::cookies::TrackingCookieStore::new()),
            settings: Arc::new(RwLock::new(settings)),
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
        let auth_state = self.auth_state.read().clone();
        let headers = auth_state.headers(&self.client_type, &self.client_type.user_agent, true);

        // Convert operations to JSON
        let ops_json: Vec<serde_json::Value> = ops.iter().map(|op| op.to_json()).collect();

        // Rate limiting - clone the Arc to avoid holding a borrow on self
        let limiter = Arc::clone(&self.gql_limiter);
        let _guard = limiter.acquire().await;

        let mut backoff = ExponentialBackoff::new(2.0, 0.2, 0.5, 60.0);
        let max_attempts = 8;
        let mut single_retry = true;
        let mut delay = 1.0;

        for _attempt in 0..max_attempts {
            match self
                .request(
                    reqwest::Method::POST,
                    "https://gql.twitch.tv/gql",
                    headers.clone(),
                    Some(serde_json::Value::Array(ops_json.clone())),
                )
                .await
            {
                Ok(mut response_json) => {
                    // Handle GQL errors
                    let mut force_retry = false;

                    // Check for errors first. Batch responses are arrays, so
                    // errors may live on individual elements rather than the top
                    // level. Inspect the first element when the body is an array.
                    let error_source = if response_json.is_array() {
                        response_json.get(0).cloned().unwrap_or(serde_json::Value::Null)
                    } else {
                        response_json.clone()
                    };
                    let errors = error_source.get("errors").and_then(|v| v.as_array()).cloned();
                    
                    if let Some(errors_array) = errors {
                        for error_dict in errors_array {
                            if let Some(message) = error_dict.get("message").and_then(|v| v.as_str()) {
                                if single_retry
                                    && (message == "service error" || message == "PersistedQueryNotFound")
                                {
                                    error!("Retrying {} for operation", message);
                                    single_retry = false;
                                    if delay < 5.0 {
                                        delay = 5.0;
                                    }
                                    force_retry = true;
                                    break;
                                } else if message == "server error" {
                                    // Nullify the key the error path points to
                                    if let Some(_data) = response_json.get_mut("data") {
                                        if let Some(path) = error_dict.get("path").and_then(|v| v.as_array()) {
                                            // Simplified - just log for now
                                            debug!("Server error at path: {:?}", path);
                                        }
                                    }
                                    break;
                                } else if message == "service timeout"
                                    || message == "request cancelled"
                                    || message == "service unavailable"
                                    || message == "context deadline exceeded"
                                {
                                    force_retry = true;
                                    break;
                                }
                            }
                        }
                    }

                    if !force_retry {
                        // Twitch batch endpoints always return an array, even for a
                        // single operation. Unwrap single-element arrays so callers
                        // can treat the response as a plain GQL object.
                        if let Some(arr) = response_json.as_array() {
                            if arr.len() == 1 {
                                return Ok(arr[0].clone());
                            }
                        }
                        return Ok(response_json);
                    }
                }
                Err(e) => {
                    error!("GQL request failed: {}", e);
                    if delay >= 60.0 {
                        return Err(e);
                    }
                }
            }

            tokio::time::sleep(Duration::from_secs_f64(delay)).await;
            delay = backoff.next_delay();
        }

        Err(MinerError::GQL("Retry loop exhausted".to_string()).into())
    }

    /// Fetch detailed data for a chunk of campaigns
    pub async fn fetch_campaigns(
        &mut self,
        campaigns_chunk: Vec<(String, serde_json::Value)>,
    ) -> Result<HashMap<String, serde_json::Value>> {
        let campaign_ids: HashMap<String, serde_json::Value> = campaigns_chunk.into_iter().collect();
        let auth_state = self.get_auth().await?;
        
        let operations: Vec<GQLOperation> = campaign_ids
            .keys()
            .map(|cid| {
                let persisted = &self.gql_queries["CampaignDetails"];
                GQLOperation::new(&persisted.operation_name, "")
                    .with_query_hash(&persisted.sha256)
                    .with_variables(serde_json::json!({
                        "channelLogin": auth_state.user_id.unwrap_or(0),
                        "dropID": cid
                    }))
            })
            .collect();

        let response_list = self.gql_request(operations).await?;
        
        let mut fetched_data: HashMap<String, serde_json::Value> = HashMap::new();
        if let Some(data_array) = response_list.as_array() {
            for response_json in data_array {
                if let Some(campaign_data) = response_json
                    .get("data")
                    .and_then(|d| d.get("user"))
                    .and_then(|u| u.get("dropCampaign"))
                {
                    if let Some(id) = campaign_data.get("id").and_then(|v| v.as_str()) {
                        fetched_data.insert(id.to_string(), campaign_data.clone());
                    }
                }
            }
        }

        // Merge campaign_ids with fetched_data
        let mut merged = campaign_ids;
        for (id, data) in fetched_data {
            merged.insert(id, data);
        }

        Ok(merged)
    }

    /// Fetch inventory (campaigns and drops)
    pub async fn fetch_inventory(&mut self) -> Result<()> {
        info!("Fetching inventory");

        // Fetch in-progress campaigns (inventory)
        let inventory_query = &self.gql_queries["Inventory"];
        let response = self
            .gql_request(vec![GQLOperation::new(
                &inventory_query.operation_name,
                "",
            )
            .with_query_hash(&inventory_query.sha256)])
            .await?;

        info!("Inventory response received");

        let inventory = response
            .get("data")
            .and_then(|d| d.get("currentUser"))
            .and_then(|c| c.get("inventory"));

        if inventory.is_none() {
            info!("Not authenticated or no inventory data available");
            return Ok(());
        }

        let inventory = inventory.unwrap();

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
        let campaigns_query = &self.gql_queries["Campaigns"];
        let response = self
            .gql_request(vec![GQLOperation::new(
                &campaigns_query.operation_name,
                "",
            )
            .with_query_hash(&campaigns_query.sha256)])
            .await?;

        let available_list = response
            .get("data")
            .and_then(|d| d.get("currentUser"))
            .and_then(|c| c.get("dropCampaigns"))
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();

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

        // Process chunks sequentially to avoid borrow issues with tokio::spawn
        for chunk in chunks {
            match self.fetch_campaigns(chunk).await {
                Ok(chunk_data) => {
                    // Merge into inventory_data
                    for (id, data) in chunk_data {
                        inventory_data.insert(id, data);
                    }
                }
                Err(e) => {
                    debug!("Failed to fetch campaign chunk: {}", e);
                }
            }
        }

        // Filter out invalid campaigns (without game)
        inventory_data.retain(|_, data| data.get("game").is_some());

        // Create DropsCampaign objects from inventory_data
        let arc = self.self_arc().await;
        self.inventory = inventory_data
            .values()
            .filter_map(|data| {
                crate::core::inventory::DropsCampaign::new(
                    arc.clone(),
                    data,
                    claimed_benefits.clone(),
                )
                .ok()
            })
            .collect();

        // Populate campaigns map (Python: twitch.py:1579)
        self.campaigns.clear();
        for campaign in &self.inventory {
            self.campaigns.insert(campaign.id.clone(), campaign.clone());
        }

        // Populate drops map (Python: twitch.py:1575)
        self.drops.clear();
        for campaign in &self.inventory {
            for (drop_id, drop) in &campaign.timed_drops {
                self.drops.insert(drop_id.clone(), drop.clone());
            }
        }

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

    /// Start the maintenance task (Python: twitch.py:1038-1067)
    async fn start_maintenance_task(&mut self) {
        // Cancel existing task if running
        if let Some(task) = self.mnt_task.take() {
            task.abort();
        }

        let self_arc = Arc::clone(&self.self_arc().await);
        
        let task = tokio::spawn(async move {
            let mut client = self_arc.lock().await;
            
            let now = chrono::Utc::now();
            let next_period = now + chrono::Duration::hours(1);
            
            loop {
                let now = chrono::Utc::now();
                if now >= next_period {
                    break;
                }
                
                let mut next_trigger = next_period;
                
                // Pop triggers that are before the next period
                while let Some(&trigger) = client.mnt_triggers.front() {
                    let trigger_time = chrono::DateTime::<chrono::Utc>::from(trigger);
                    if trigger_time <= next_trigger {
                        client.mnt_triggers.pop_front();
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
                    client.change_state(State::ChannelsCleanup);
                }
            }
            
            // This triggers a restart of this task every (up to) 60 minutes
            info!("Maintenance task requests a reload");
            client.change_state(State::InventoryFetch);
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

    /// Get live streams for a specific game
    pub async fn get_live_streams(
        &mut self,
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

        let response = self.gql_request(vec![operation]).await?;

        let mut channels = Vec::new();
        
        if let Some(game_data) = response.get("data").and_then(|d| d.get("game")) {
            if let Some(streams) = game_data.get("streams").and_then(|s| s.get("edges")).and_then(|e| e.as_array()) {
                for stream in streams {
                    if let Some(node) = stream.get("node") {
                        if let Some(_broadcaster) = node.get("broadcaster") {
                            match Channel::from_directory(
                                Arc::clone(&self.self_arc().await),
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

    /// Bulk check online status for channels
    pub async fn bulk_check_online(&mut self, channels: &mut [Arc<tokio::sync::Mutex<Channel>>]) -> Result<()> {
        if channels.is_empty() {
            return Ok(());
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
            match self.gql_request(chunk).await {
                Ok(json) => {
                    if let Some(data_array) = json.as_array() {
                        for response_json in data_array {
                            if let Some(channel_data) = response_json.get("data").and_then(|d| d.get("user")) {
                                if let Some(id) = channel_data.get("id").and_then(|v| v.as_i64()).or_else(|| channel_data.get("id").and_then(|v| v.as_str()).and_then(|s| s.parse::<i64>().ok())) {
                                    acl_streams_map.insert(id, channel_data.clone());
                                }
                            }
                        }
                    }
                }
                Err(e) => {
                    debug!("Failed to fetch stream info batch: {}", e);
                }
            }
        }

        // If available_drops_check is enabled, fetch available drops for online channels
        let mut acl_available_drops_map: std::collections::HashMap<i64, Vec<serde_json::Value>> = std::collections::HashMap::new();
        
        if self.settings.read().available_drops_check() {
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
                    match self.gql_request(chunk).await {
                        Ok(json) => {
                            if let Some(data_array) = json.as_array() {
                                for response_json in data_array {
                                    if let Some(available_info) = response_json.get("data").and_then(|d| d.get("channel")) {
                                        if let Some(id) = available_info.get("id").and_then(|v| v.as_i64()).or_else(|| available_info.get("id").and_then(|v| v.as_str()).and_then(|s| s.parse::<i64>().ok())) {
                                            let drops = available_info
                                                .get("viewerDropCampaigns")
                                                .and_then(|v| v.as_array())
                                                .cloned()
                                                .unwrap_or_default();
                                            acl_available_drops_map.insert(id, drops);
                                        }
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            debug!("Failed to fetch available drops batch: {}", e);
                        }
                    }
                }
            }
        }

        // Update each channel with the results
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
                    channel.external_update(channel_data, &available_drops);
                }
            }
        }

        Ok(())
    }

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
        let game = channel.game();
        match game {
            Some(game) => {
                self.wanted_games
                    .iter()
                    .position(|g| g.name == game.name)
                    .map(|pos| pos as i64)
                    .unwrap_or(max_int)
            }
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
        let name = match self.channels.get(&channel_id) {
            Some(ch) => ch.lock().await.name().to_string(),
            None => String::new(),
        };
        {
            let mut watching = self.watching_channel.write();
            *watching = Some(channel_id);
        }
        if update_status {
            let status_text = format!("Watching: {}", name);
            self.print(&status_text);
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
    pub async fn run(&mut self) -> Result<()> {
        info!("Starting main run loop");

        // Get auth state
        info!("Getting auth state...");
        let auth_state = self.get_auth().await?;
        info!("Got auth state, user_id: {:?}", auth_state.user_id);

        // Start websocket pool
        info!("Starting websocket pool...");
        self.websocket.lock().await.start().await?;
        info!("Websocket pool started");

        // Add default topics
        info!("Adding default topics...");
        let default_topics: std::collections::HashSet<_> = vec![
            crate::core::websocket::WebsocketTopic::User {
                topic_type: "Drops".to_string(),
                user_id: auth_state.user_id.unwrap_or(0),
            },
            crate::core::websocket::WebsocketTopic::User {
                topic_type: "Notifications".to_string(),
                user_id: auth_state.user_id.unwrap_or(0),
            },
        ]
        .into_iter()
        .collect();
        self.websocket.lock().await.add_topics(default_topics)?;
        info!("Added default topics");

        // Change to InventoryFetch state before entering loop
        self.change_state(State::InventoryFetch);

        // Main state machine loop
        info!("Entering main state machine loop");
        loop {
            let current_state = self.state();
            info!("Current state: {:?}", current_state);

            match current_state {
                State::Idle => {
                    info!("State: Idle");
                    
                    // Stop watching any channel
                    self.stop_watching();
                    
                    // Wait for state_change signal (Python clears _state_change and waits)
                    // In Python, this would wait for websocket notifications or periodic timers
                    // to trigger InventoryFetch via state_change
                    self.state_change.notified().await;
                }
                State::InventoryFetch => {
                    info!("State: InventoryFetch");
                    
                    // Ensure websocket is running
                    let mut ws_pool = self.websocket.lock().await;
                    if !ws_pool.is_running() {
                        ws_pool.start().await?;
                    }
                    drop(ws_pool);
                    
                    // Fetch inventory
                    match self.fetch_inventory().await {
                        Ok(()) => {
                            info!("Inventory fetched successfully");
                        }
                        Err(e) => {
                            error!("Failed to fetch inventory: {}", e);
                        }
                    }
                    
                    // Save state after successful inventory fetch
                    if let Err(e) = self.save(false) {
                        warn!("Failed to save state after inventory fetch: {}", e);
                    }
                    
                    self.change_state(State::GamesUpdate);
                }
                State::GamesUpdate => {
                    info!("State: GamesUpdate");

                    // Claim drops from expired and active campaigns
                    // (Python: for campaign in inventory: if not upcoming: for drop in drops: if drop.can_claim: claim)
                    let now = chrono::Utc::now();
                    let mut campaigns_to_claim: Vec<(String, serde_json::Value)> = Vec::new();
                    
                    for campaign in &self.inventory {
                        let campaign_id = &campaign.id;
                        
                        // Skip upcoming campaigns
                        if now < campaign.starts_at {
                            continue;
                        }
                        
                        // Check if any drops can be claimed
                        for drop in campaign.drops() {
                            let drop_id = &drop.base.id;
                            let claim_id = &drop.base.claim_id;
                            
                            // Can claim if: claim_id exists, not already claimed, and within 24h of campaign end
                            if drop.base.can_claim(campaign.ends_at) {
                                campaigns_to_claim.push((campaign_id.clone(), serde_json::json!({})));
                                debug!("Drop {} can be claimed (claim_id: {:?})", drop_id, claim_id);
                            }
                        }
                    }
                    
                    if !campaigns_to_claim.is_empty() {
                        info!("Found {} campaigns with claimable drops", campaigns_to_claim.len());
                        
                        // Claim each drop via GQL mutation
                        for (campaign_id, _) in &campaigns_to_claim {
                            // Find the campaign in inventory (clone to avoid borrow conflicts)
                            let campaign = match self.inventory.iter().find(|c| &c.id == campaign_id) {
                                Some(c) => c.clone(),
                                None => continue,
                            };
                            
                            let campaign_name = campaign.name.clone();
                            
                            // Find drops that can be claimed (clone drops to avoid borrow conflicts)
                            let drops: Vec<_> = campaign.drops().collect();
                            for drop in drops {
                                let claim_id = drop.base.claim_id.clone();
                                let is_claimed = drop.base.is_claimed;
                                
                                if let Some(claim_id) = claim_id {
                                    if !is_claimed {
                                        // Build ClaimDrop mutation
                                        let claim_query = &self.gql_queries["ClaimDrop"];
                                        let claim_op = GQLOperation::new(
                                            &claim_query.operation_name,
                                            ""
                                        ).with_query_hash(&claim_query.sha256)
                                        .with_variables(serde_json::json!({
                                            "input": {
                                                "dropInstanceID": claim_id
                                            }
                                        }));
                                        
                                        match self.gql_request(vec![claim_op]).await {
                                            Ok(response) => {
                                                // Check response for success
                                                if let Some(data) = response.get("data") {
                                                    if let Some(claim_result) = data.get("claimDropRewards") {
                                                        if !claim_result.is_null() {
                                                            let status = claim_result.get("status").and_then(|v| v.as_str()).unwrap_or("");
                                                            if status == "ELIGIBLE_FOR_ALL" || status == "DROP_INSTANCE_ALREADY_CLAIMED" {
                                                                info!("Claimed drop {} from campaign: {}", &drop.base.id, campaign_name);
                                                                
                                                                // Update isClaimed in inventory
                                                                if let Some(inv_campaign) = self.inventory.iter_mut().find(|c| &c.id == campaign_id) {
                                                                    if let Some(inv_drop) = inv_campaign.timed_drops.get_mut(&drop.base.id) {
                                                                        inv_drop.base.is_claimed = true;
                                                                    }
                                                                }
                                                            } else {
                                                                warn!("Failed to claim drop {} from {}: status {}", &drop.base.id, campaign_name, status);
                                                            }
                                                        }
                                                    } else if let Some(errors) = data.get("errors").and_then(|v| v.as_array()) {
                                                        if !errors.is_empty() {
                                                            warn!("GQL errors claiming drop {} from {}: {:?}", &drop.base.id, campaign_name, errors);
                                                        }
                                                    }
                                                }
                                            }
                                            Err(e) => {
                                                warn!("GQL request failed claiming drop {} from {}: {}", &drop.base.id, campaign_name, e);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }

                    // Sort campaigns based on priority_mode (Python lines 744-755)
                    let mut sorted_campaigns: Vec<crate::core::inventory::DropsCampaign> = self.inventory.clone();
                    let priority_only = {
                        let priority_mode = self.settings.read().priority_mode();
                        priority_mode == crate::constants::PriorityMode::PriorityOnly
                    };
                    if !priority_only {
                        let priority_mode = self.settings.read().priority_mode();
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
                        let settings_guard = self.settings.read();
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
                    self.wanted_games.clear();

                    // Get settings (exclude, priority, priority_mode)
                    let (exclude, priority, priority_mode) = {
                        let settings = self.settings.read();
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

                        if not_excluded && in_priority && !self.wanted_games.contains(&game) {
                            self.wanted_games.push(game);
                        }
                    }

                    info!("Found {} wanted games", self.wanted_games.len());

                    // Set full cleanup flag for the next ChannelsCleanup pass
                    self.full_cleanup = true;

                    // Restart watching so the watch loop picks up new state
                    self.restart_watching();

                    self.change_state(State::ChannelsCleanup);
                }
                State::ChannelsCleanup => {
                    info!("State: ChannelsCleanup");

                    // Use and reset the full_cleanup flag (Python lines 773, 790)
                    let full_cleanup = self.full_cleanup;
                    self.full_cleanup = false;
                    
                    // Determine which channels to remove
                    let to_remove_channels: Vec<i64> = if self.wanted_games.is_empty() || full_cleanup {
                        // No games selected or full cleanup: remove everything
                        self.channels.keys().cloned().collect()
                    } else {
                        // Remove channels that:
                        // - aren't ACL-based
                        // - and are offline OR online but not streaming a wanted game
                        self.channels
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
                                                            self.wanted_games.contains(game)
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
                        // Remove websocket topics for these channels
                        let mut topics_to_remove: std::collections::HashSet<String> = std::collections::HashSet::new();
                        for channel_id in &to_remove_channels {
                            topics_to_remove.insert(
                                crate::core::websocket::WebsocketTopic::Channel {
                                    topic_type: "StreamState".to_string(),
                                    channel_id: *channel_id,
                                }
                                .to_string()
                            );
                            topics_to_remove.insert(
                                crate::core::websocket::WebsocketTopic::Channel {
                                    topic_type: "StreamUpdate".to_string(),
                                    channel_id: *channel_id,
                                }
                                .to_string()
                            );
                        }
                        
                        // Remove topics from websocket pool
                        let mut ws_pool = self.websocket.lock().await;
                        ws_pool.remove_topics(topics_to_remove);
                        
                        // Remove channels from inventory
                        for channel_id in &to_remove_channels {
                            if let Some(channel_arc) = self.channels.remove(channel_id) {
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
                    
                    if !self.wanted_games.is_empty() {
                        self.change_state(State::ChannelsFetch);
                    } else {
                        // With no games available, switch to IDLE after cleanup
                        self.print("No campaigns available");
                        self.change_state(State::Idle);
                    }
                }
                State::ChannelsFetch => {
                    info!("State: ChannelsFetch");
                    
                    if self.wanted_games.is_empty() {
                        info!("No wanted games, skipping channel fetch");
                        self.change_state(State::Idle);
                        continue;
                    }
                    
                    info!("Wanted games: {:?}", self.wanted_games.iter().map(|g| &g.name).collect::<Vec<_>>());
                    
                    // Start with all current channels, clear the memory
                    let mut new_channels: Vec<Arc<tokio::sync::Mutex<crate::core::channel::Channel>>> = 
                        self.channels.values().cloned().collect();
                    self.channels.clear();
                    
                    // Split campaigns into ACL-based and no-ACL games
                    let mut no_acl_games: Vec<crate::utils::Game> = Vec::new();
                    let mut acl_channels_json: Vec<serde_json::Value> = Vec::new();
                    
                    // Calculate next_hour for can_earn_within check
                    let next_hour = chrono::Utc::now() + chrono::Duration::hours(1);
                    
                    // Clone inventory to avoid borrow issues
                    let inventory_clone = self.inventory.clone();
                    
                    for campaign in &inventory_clone {
                        // Check if campaign's game is in wanted_games
                        let campaign_game_name = &campaign.game.name;
                        
                        let is_wanted = self.wanted_games.iter().find(|g| g.name == *campaign_game_name).is_some();
                        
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
                    
                    // bulk_check_online for ACL channels
                    if !acl_channels_json.is_empty() {
                        info!("Checking online status for {} ACL channels", acl_channels_json.len());
                        
                        // Create Channel objects from JSON
                        let mut acl_channel_objs: Vec<Arc<tokio::sync::Mutex<crate::core::channel::Channel>>> = Vec::new();
                        let self_arc_ref = self.self_arc().await;
                        debug!("bulk_check_online: got self_arc, starting from_acl loop over {} channels", acl_channels_json.len());
                        
                        for channel_data in acl_channels_json {
                            match crate::core::channel::Channel::from_acl(self_arc_ref.clone(), &channel_data) {
                                Ok(ch) => {
                                    acl_channel_objs.push(Arc::new(tokio::sync::Mutex::new(ch)));
                                }
                                Err(e) => {
                                    warn!("Failed to create ACL channel: {}", e);
                                }
                            }
                        }
                        
                        debug!("bulk_check_online: from_acl loop done, built {} channel objs, calling bulk_check_online", acl_channel_objs.len());
                        // Check online status
                        if let Err(e) = self.bulk_check_online(&mut acl_channel_objs).await {
                            error!("Failed to bulk check online: {}", e);
                        }
                        
                        // Add to new_channels
                        new_channels.extend(acl_channel_objs);
                    }
                    
                    // For each no-ACL game, get live streams with drops enabled.
                    // NOTE: Python uses get_live_streams' default limit of 20 and
                    // Twitch caps the directory `first` argument at 100, so do not
                    // pass MAX_CHANNELS (199) here or the query errors out.
                    for game in &no_acl_games {
                        info!("Fetching live streams for game: {}", game.name);
                        match self.get_live_streams(game, 20, true).await {
                            Ok(streams) => {
                                info!("Found {} channels for {}", streams.len(), game.name);
                                new_channels.extend(streams);
                            }
                            Err(e) => {
                                error!("Failed to fetch live streams for {}: {}", game.name, e);
                            }
                        }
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
                        let priority = self.get_priority(&guard);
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
                    
                    // Store the new channels
                    for channel in &new_channels {
                        let channel_lock = channel.lock().await;
                        self.channels.insert(channel_lock.id, Arc::clone(channel));
                    }
                    
                    info!("Stored {} channels", self.channels.len());

                    {
                        let mut online_count = 0usize;
                        let mut drops_count = 0usize;
                        let mut watchable_count = 0usize;
                        for ch in self.channels.values() {
                            let guard = ch.lock().await;
                            if guard.online() { online_count += 1; }
                            if guard.drops_enabled() { drops_count += 1; }
                            if self.can_watch(&guard) { watchable_count += 1; }
                        }
                        info!("Channel diagnostics: {} online, {} drops_enabled, {} watchable", online_count, drops_count, watchable_count);
                    }
                    
                    // Subscribe to websocket topics for these channels
                    let mut topics_to_add: std::collections::HashSet<crate::core::websocket::WebsocketTopic> = std::collections::HashSet::new();
                    for channel_id in self.channels.keys() {
                        topics_to_add.insert(
                            crate::core::websocket::WebsocketTopic::Channel {
                                topic_type: "StreamState".to_string(),
                                channel_id: *channel_id,
                            }
                        );
                        topics_to_add.insert(
                            crate::core::websocket::WebsocketTopic::Channel {
                                topic_type: "StreamUpdate".to_string(),
                                channel_id: *channel_id,
                            }
                        );
                    }
                    
                    if !topics_to_add.is_empty() {
                        let mut ws_pool = self.websocket.lock().await;
                        if let Err(e) = ws_pool.add_topics(topics_to_add) {
                            error!("Failed to add websocket topics: {}", e);
                        }
                        info!("Subscribed to {} channels", self.channels.len());
                    }
                    
                    // Relink watching channel after cleanup, or stop watching if it no longer qualifies
                    let watching_id = *self.watching_channel.read();
                    if let Some(old_id) = watching_id {
                        if let Some(new_watching) = self.channels.get(&old_id) {
                            let new_watching_lock = new_watching.lock().await;
                            if self.can_watch(&new_watching_lock) {
                                // Update the watching channel to point to the new object
                                let mut watching_guard = self.watching_channel.write();
                                *watching_guard = Some(old_id);
                                info!("Relinked watching channel: {}", new_watching_lock.name());
                            } else {
                                // We've removed a channel we were watching
                                self.stop_watching();
                                info!("Stopped watching channel {} (no longer qualifies)", old_id);
                            }
                        } else {
                            // Channel was removed
                            self.stop_watching();
                            info!("Stopped watching channel {} (removed)", old_id);
                        }
                    }
                    
                    // Pre-display the active drop with a subtracted minute
                    // Find first channel we can watch and display its active campaign's first drop
                    for channel in self.channels.values() {
                        let channel_lock = channel.lock().await;
                        if self.can_watch(&channel_lock) {
                            if let Some(active_campaign) = self.get_active_campaign(Some(&channel_lock)) {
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
                    
                    info!("Finished ChannelsFetch processing: {} channels stored, transitioning to ChannelSwitch", self.channels.len());
                    self.change_state(State::ChannelSwitch);
                }
                State::ChannelSwitch => {
                    info!("State: ChannelSwitch");

                    // Get the current watching channel
                    let current_channel_id = *self.watching_channel.read();

                    // Find a new channel to watch based on should_switch logic
                    // (Python lines 917-955)
                    let mut new_watching: Option<(i64, Arc<tokio::sync::Mutex<crate::core::channel::Channel>>)> = None;

                    // Sort channels by priority (get_priority) and find the first
                    // channel that qualifies for a switch
                    let mut channels_sorted: Vec<(i64, Arc<tokio::sync::Mutex<crate::core::channel::Channel>>, i64)> =
                        self.channels.iter().map(|(id, ch)| (*id, Arc::clone(ch), 0i64)).collect();

                    // Compute priorities for sorting
                    {
                        for entry in channels_sorted.iter_mut() {
                            let channel = entry.1.lock().await;
                            entry.2 = self.get_priority(&channel);
                        }
                    }
                    channels_sorted.sort_by_key(|e| e.2);

                    // Get the current watching channel object if it exists
                    let watching_channel_obj: Option<Arc<tokio::sync::Mutex<crate::core::channel::Channel>>> =
                        current_channel_id.and_then(|id| self.channels.get(&id).cloned());

                    for (channel_id, channel_arc, _priority) in &channels_sorted {
                        let channel = channel_arc.lock().await;
                        let watching_ref = match watching_channel_obj.as_ref() {
                            Some(w) => Some(w.lock().await),
                            None => None,
                        };
                        let watching_opt = watching_ref.as_ref().map(|w| &**w);

                        if self.should_switch(&channel, watching_opt) {
                            new_watching = Some((*channel_id, Arc::clone(channel_arc)));
                            break;
                        }
                    }

                    if let Some((channel_id, channel_arc)) = new_watching {
                        let channel_name = {
                            let channel = channel_arc.lock().await;
                            channel.name().to_string()
                        };

                        info!("Switching to channel: {} (ID: {})", channel_name, channel_id);

                        // Update watching channel
                        self.watch(channel_id, true).await;

                        // Send watch payload
                        {
                            let channel = channel_arc.lock().await;
                            if let Some(ref stream) = channel.stream {
                                let user_id = self.auth_state.read().user_id.unwrap_or(0);
                                let payload = {
                                    let stream_guard = stream.read();
                                    stream_guard.gql_payload(user_id).await
                                };
                                match payload {
                                    Ok(payload) => {
                                        info!("Sending watch payload to channel {}", channel_name);

                                        let variables = payload.variables.clone().unwrap_or_else(|| serde_json::json!({}));
                                        let ops = vec![GQLOperation::new(
                                            &payload.operation_name,
                                            "",
                                        )
                                        .with_query_hash(&payload.sha256)
                                        .with_variables(variables)];

                                        match self.gql_request(ops).await {
                                            Ok(_response) => {
                                                debug!("Successfully sent watch payload to {}", channel_name);
                                            }
                                            Err(e) => {
                                                warn!("Failed to send watch payload to {}: {}", channel_name, e);
                                            }
                                        }
                                    }
                                    Err(e) => {
                                        warn!("Failed to create watch payload for {}: {}", channel_name, e);
                                    }
                                }
                            }
                        }
                    } else if let Some(current_id) = current_channel_id {
                        // No better switch target: check if we can keep watching
                        // the current channel
                        let can_keep = match self.channels.get(&current_id) {
                            Some(ch) => {
                                let channel = ch.lock().await;
                                self.can_watch(&channel)
                            }
                            None => false,
                        };

                        if can_keep {
                            let channel_name = match self.channels.get(&current_id) {
                                Some(ch) => ch.lock().await.name().to_string(),
                                None => String::new(),
                            };
                            info!("Continuing to watch {}", channel_name);
                            // Stay in the watching loop without changing state
                            // (Python clears the state change flag here)
                        } else {
                            // Not watching anything and nothing to watch
                            info!("No channels available to watch");
                            self.print("No channels available");
                            self.change_state(State::Idle);
                            continue;
                        }
                    } else {
                        info!("No channels available to switch to");
                    }

                    // Go back to Restart state to continue the normal cycle
                    self.change_state(State::Restart);
                }
                State::Restart => {
                    info!("State: Restart");
                    
                    // Get settings for channel selection (clone to avoid borrow issues)
                    let (exclude_list, priority_list, priority_mode) = {
                        let settings = self.settings.read();
                        (
                            settings.exclude().clone(),
                            settings.priority().to_vec(),
                            settings.priority_mode(),
                        )
                    };
                    
                    // Find the best channel to watch based on drop progress
                    let mut channel_to_watch: Option<(i64, Arc<tokio::sync::Mutex<crate::core::channel::Channel>>)> = None;
                    let mut best_priority = f64::MIN;
                    
                    {
                        let drop_progress = {
                            let guard = self.drop_progress.read();
                            guard.clone()
                        };
                        
                        for (channel_id, channel_arc) in &self.channels {
                            // Use the new priority calculation with settings
                            if let Some((id, score)) = crate::core::channel::Channel::get_watch_priority(
                                *channel_id,
                                &Arc::clone(channel_arc),
                                &drop_progress,
                                &exclude_list,
                                &priority_list,
                                priority_mode,
                            ).await {
                                if score > best_priority {
                                    best_priority = score;
                                    channel_to_watch = Some((id, Arc::clone(channel_arc)));
                                }
                            }
                        }
                    }
                    
                    if let Some((channel_id, channel_arc)) = channel_to_watch {
                        let channel_name = {
                            let channel = channel_arc.lock().await;
                            channel.name().to_string()
                        };
                        
                        info!("Watching channel: {} (ID: {})", channel_name, channel_id);
                        
                        // Store the channel we're watching for drop progress tracking
                        self.watch(channel_id, false).await;
                        
                        // Send watch payload via GQL
                        let last_sent = std::time::Instant::now();
                        {
                            let channel = channel_arc.lock().await;
                            if let Some(ref stream) = channel.stream {
                                let user_id = self.auth_state.read().user_id.unwrap_or(0);
                                let payload = {
                                    let stream_guard = stream.read();
                                    stream_guard.gql_payload(user_id).await
                                };
                                match payload {
                                    Ok(payload) => {
                                        info!("Sending watch payload to channel {}", channel_name);
                                        
                                        let variables = payload.variables.clone().unwrap_or_else(|| serde_json::json!({}));
                                        let ops = vec![GQLOperation::new(
                                            &payload.operation_name,
                                            "",
                                        )
                                        .with_query_hash(&payload.sha256)
                                        .with_variables(variables)];
                                        
                                        match self.gql_request(ops).await {
                                            Ok(_response) => {
                                                debug!("Successfully sent watch payload to {}", channel_name);
                                            }
                                            Err(e) => {
                                                warn!("Watch requested failed for channel: {}", channel_name);
                                                debug!("Failed to send watch payload to {}: {}", channel_name, e);
                                            }
                                        }
                                    }
                                    Err(e) => {
                                        warn!("Failed to create watch payload for {}: {}", channel_name, e);
                                    }
                                }
                            }
                        }
                        
                        // Watch loop: continue until watch interval expires or channel goes offline
                        let interval = crate::constants::WATCH_INTERVAL_SECONDS;
                        loop {
                            // Check if channel is still online
                            let is_online = {
                                let channel = channel_arc.lock().await;
                                channel.online()
                            };
                            
                            if !is_online {
                                info!("Channel {} went offline, stopping watch", channel_name);
                                break;
                            }
                            
                            // Wait for ~15 seconds for progress update
                            let elapsed = last_sent.elapsed().as_secs_f64();
                            let sleep_time = 15.0 - elapsed.min(15.0);
                            if sleep_time > 0.0 {
                                tokio::time::sleep(Duration::from_secs_f64(sleep_time)).await;
                            }
                            
                            // Check if minute is almost done (TODO: implement gui.progress.minute_almost_done())
                            // For now, we'll just query GQL for current drop status
                            let current_drop_query = &self.gql_queries["CurrentDrop"];
                            let current_drop_op = GQLOperation::new(
                                &current_drop_query.operation_name,
                                ""
                            ).with_query_hash(&current_drop_query.sha256)
                             .with_variables(serde_json::json!({
                                 "channelID": channel_id.to_string()
                             }));
                            
                            match self.gql_request(vec![current_drop_op]).await {
                                Ok(response) => {
                                    // Extract drop data from response
                                    let drop_data = response.get("data")
                                        .and_then(|d| d.get("currentUser"))
                                        .and_then(|u| u.get("dropCurrentSession"));
                                    
                                    let mut handled = false;
                                    
                                    if let Some(drop_data) = drop_data {
                                        let drop_id = drop_data.get("dropID").and_then(|v| v.as_str()).unwrap_or("");
                                        let current_minutes = drop_data.get("currentMinutesWatched").and_then(|v| v.as_i64()).unwrap_or(0);
                                        
                                        // Get the drop from our flat drops map (Python: twitch.py:1008)
                                        let drop_info = self.drops.get(drop_id);
                                        
                                        if let Some(drop_info) = drop_info {
                                            let campaign_name = &drop_info.base.campaign_id;
                                            let required_minutes = drop_info.required_minutes as i64;
                                            
                                            info!("Drop progress from GQL: {} ({}, {}/{})", 
                                                  drop_id, campaign_name, current_minutes, required_minutes);
                                            
                                            // Update drop progress in memory
                                            let mut progress_map = self.drop_progress.write();
                                            let progress = crate::core::channel::DropProgress::new(
                                                drop_id.to_string(),
                                                channel_id,
                                                current_minutes,
                                                required_minutes,
                                            );
                                            
                                            // Check if this drop just completed
                                            let was_complete = progress_map.get(drop_id).map(|p| p.is_complete()).unwrap_or(false);
                                            let is_now_complete = progress.is_complete();
                                            
                                            progress_map.insert(drop_id.to_string(), progress);
                                            
                                            // If drop just completed, log it and trigger channel switch
                                            if !was_complete && is_now_complete {
                                                info!("Drop {} completed on channel {}!", drop_id, channel_id);
                                                // Trigger a restart to pick a new channel
                                                self.change_state(crate::constants::State::Restart);
                                                return Ok(());
                                            }
                                            
                                            handled = true;
                                        }
                                    }
                                    
                                    // Solution 2: If GQL fails, bump minutes on active campaign
                                    if !handled {
                                        let channel = channel_arc.lock().await;
                                        let active_campaign = self.get_active_campaign(Some(&channel));
                                        
                                        if let Some(campaign) = active_campaign {
                                            // Python: active_campaign.bump_minutes(channel)
                                            // This bumps minutes on all drops in the campaign
                                            let campaign_id = campaign.id.clone();
                                            let campaign_name = campaign.name.clone();
                                            let game_name = campaign.game.name.clone();
                                            
                                            let mut bumped_any = false;
                                            for campaign_mut in &mut self.inventory {
                                                if campaign_mut.id == campaign_id {
                                                    if campaign_mut.bump_minutes(&self.drops) {
                                                        bumped_any = true;
                                                    }
                                                }
                                            }
                                            
                                            if bumped_any {
                                                warn!("At least one of the drops in campaign \"{}({})\" has reached the maximum extra minutes limit!", campaign_name, game_name);
                                                self.change_state(State::ChannelSwitch);
                                            }
                                        } else {
                                            debug!("No active drop could be determined");
                                        }
                                    }
                                }
                                Err(e) => {
                                    debug!("Failed to query current drop: {}", e);
                                }
                            }
                            
                            // Wait for the rest of the interval
                            let elapsed = last_sent.elapsed().as_secs_f64();
                            let interval_f64 = interval as f64;
                            let remaining = interval_f64 - elapsed.min(interval_f64);
                            if remaining > 0.0 {
                                // Use watching_restart with timeout (like Python's _watch_sleep)
                                let restart = Arc::clone(&self.watching_restart);
                                match tokio::time::timeout(Duration::from_secs_f64(remaining), restart.notified()).await {
                                    Ok(_) => {
                                        debug!("Watch restart notified, breaking watch loop");
                                        break;
                                    }
                                    Err(_) => {
                                        // Timeout expired, continue to next iteration
                                        debug!("Watch interval expired, continuing");
                                    }
                                }
                            } else {
                                break;
                            }
                        }
                        
                        info!("Watch cycle complete for channel {}", channel_name);
                        
                        // Clear watching channel after watch cycle
                        self.stop_watching();
                    } else {
                        info!("No online channels to watch");
                    }
                    
                    // Log drop progress summary
                    {
                        let progress_map = self.drop_progress.read();
                        if !progress_map.is_empty() {
                            info!("Drop progress tracking: {} drops being tracked", progress_map.len());
                            for (drop_id, progress) in progress_map.iter() {
                                debug!("  {}: {}/{} minutes ({}%)", 
                                    drop_id, 
                                    progress.current_minutes, 
                                    progress.required_minutes,
                                    progress.progress_percent()
                                );
                            }
                        }
                    }
                    
                    self.change_state(State::Idle);
                }
                State::Exit => {
                    info!("State: Exit, shutting down");
                    break;
                }
            }
        }

        Ok(())
    }

    /// Process websocket message for stream state updates
    pub async fn process_stream_state(&mut self, channel_id: i64, message: &serde_json::Value) -> Result<()> {
        debug!("Processing stream state update for channel {}", channel_id);
        
        let msg_type = message.get("type").and_then(|v| v.as_str()).unwrap_or("");
        
        // Get the channel if it exists
        let channel_arc = match self.channels.get(&channel_id) {
            Some(arc) => Arc::clone(arc),
            None => {
                debug!("Channel {} not found in channels map", channel_id);
                return Ok(());
            }
        };
        
        match msg_type {
            "viewcount" => {
                let viewers = message.get("viewers").and_then(|v| v.as_i64()).unwrap_or(0);
                debug!("Channel {} viewer count: {}", channel_id, viewers);
                
                // Update channel viewers
                let channel = channel_arc.lock().await;
                channel.set_viewers(viewers);
            }
            "stream-up" => {
                info!("Channel {} went online", channel_id);
                
                // Create a Stream object from the websocket message
                let mut channel = channel_arc.lock().await;
                
                // Extract stream data from the message
                let broadcast_id = message.get("broadcast_id")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0);
                
                let viewers = message.get("viewers")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0);
                
                let title = message.get("title")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                
                // Extract game info
                let game = message.get("game").and_then(|g| {
                    let game_id = g.get("id").and_then(|v| v.as_i64())?;
                    let game_name = g.get("name").and_then(|v| v.as_str())?;
                    Some(crate::utils::Game::new(game_id as u64, game_name.to_string()))
                });
                
                // Create a temporary Arc<RwLock<Channel>> for the Stream
                // We'll use the channel's own twitch reference
                let twitch_arc = Arc::clone(&channel.twitch);
                let temp_channel = Arc::new(parking_lot::RwLock::new(
                    crate::core::channel::Channel {
                        twitch: twitch_arc,
                        id: channel.id,
                        login: channel.login.clone(),
                        display_name: channel.display_name.clone(),
                        spade_url: channel.spade_url.clone(),
                        stream: None,
                        pending_stream_up: None,
                        acl_based: channel.acl_based,
                    }
                ));
                
                // Create the Stream
                let stream = crate::core::channel::Stream::new(
                    temp_channel,
                    broadcast_id,
                    game,
                    viewers,
                    title,
                    true, // TODO: check settings.available_drops_check
                );
                
                // Set the stream on the channel
                channel.stream = Some(Arc::new(parking_lot::RwLock::new(stream)));
                
                info!("Created Stream object for channel {} (broadcast_id: {})", channel_id, broadcast_id);
                
                // Spawn delayed task to verify stream is actually online (mirrors Python's check_online)
                channel.check_online();
            }
            "stream-down" => {
                info!("Channel {} went offline", channel_id);
                
                let mut channel = channel_arc.lock().await;
                channel.set_offline();
            }
            "commercial" => {
                let duration = message.get("duration").and_then(|v| v.as_i64()).unwrap_or(0);
                debug!("Channel {} commercial break: {} seconds", channel_id, duration);
            }
            _ => {
                debug!("Unknown stream state message type: {}", msg_type);
            }
        }
        
        Ok(())
    }

    /// Process websocket message for stream updates (title, game changes)
    pub async fn process_stream_update(&mut self, channel_id: i64, message: &serde_json::Value) -> Result<()> {
        debug!("Processing stream update for channel {}", channel_id);
        
        let old_game = message.get("old_game").and_then(|v| v.as_str()).unwrap_or("");
        let new_game = message.get("game").and_then(|v| v.as_str()).unwrap_or("");
        
        if old_game != new_game {
            info!("Channel {} changed game: {} -> {}", channel_id, old_game, new_game);
        }
        
        // Update the channel's stream if it exists
        let channel_arc = self.channels.get(&channel_id).cloned();
        if let Some(channel_arc) = channel_arc {
            let channel = channel_arc.lock().await;
            
            // Update stream game if present
            if let Some(game_data) = message.get("game") {
                if let Some(stream) = channel.stream.clone() {
                    let mut stream_guard = stream.write();
                    
                    let game_id = game_data.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
                    let game_name = game_data.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    
                    if game_id > 0 {
                        stream_guard.game = Some(crate::utils::Game::new(game_id as u64, game_name.to_string()));
                        info!("Updated stream game for channel {} to {}", channel_id, game_name);
                    }
                }
            }
            
            // Update stream title if present
            if let Some(title) = message.get("title").and_then(|v| v.as_str()) {
                if let Some(stream) = channel.stream.clone() {
                    let mut stream_guard = stream.write();
                    stream_guard.title = title.to_string();
                    debug!("Updated stream title for channel {}", channel_id);
                }
            }
        }
        
        Ok(())
    }

    /// Process websocket message for drop progress and claims
    pub async fn process_drops(&mut self, _user_id: i64, message: &serde_json::Value) -> Result<()> {
        let msg_type = message.get("type").and_then(|v| v.as_str()).unwrap_or("");
        
        if msg_type != "drop-progress" && msg_type != "drop-claim" {
            return Ok(());
        }
        
        let data = message.get("data");
        if data.is_none() {
            return Ok(());
        }
        let data = data.unwrap();
        
        let drop_id = data.get("drop_id").and_then(|v| v.as_str()).unwrap_or("");
        
        if msg_type == "drop-claim" {
            let drop_instance_id = data.get("drop_instance_id").and_then(|v| v.as_str()).unwrap_or("");
            
            // Find the drop in inventory and update its claim_id
            let mut found_drop = false;
            let mut campaign_ends_at = chrono::Utc::now();
            
            // Use the flat drops map for O(1) lookup (Python: twitch.py:1247)
            if self.drops.contains_key(drop_id) {
                // Find the campaign to get its ends_at
                for campaign in &mut self.inventory {
                    if campaign.timed_drops.contains_key(drop_id) {
                        campaign_ends_at = campaign.ends_at;
                        if let Some(campaign_drop) = campaign.timed_drops.get_mut(drop_id) {
                            campaign_drop.base.update_claim(drop_instance_id.to_string());
                        }
                        found_drop = true;
                        info!("Drop claimed: {} (instance: {})", drop_id, drop_instance_id);
                        break;
                    }
                }
            }
            
            if !found_drop {
                error!("Received a drop claim ID for a non-existing drop: {}\nDrop claim ID: {}", drop_id, drop_instance_id);
                return Ok(());
            }
            
            // Re-fetch current drop via GQL to check if next drop is available
            // Python waits 4 seconds before starting the loop
            tokio::time::sleep(Duration::from_secs(4)).await;
            
            // Get the channel we're watching
            let watching_channel_id = {
                let watching = self.watching_channel.read();
                *watching
            };
            
            if let Some(channel_id) = watching_channel_id {
                let mut attempts = 0;
                let max_attempts = 8;
                
                while attempts < max_attempts {
                    attempts += 1;
                    
                    // Fetch current drop with channelID variable
                    let current_drop_query = &self.gql_queries["CurrentDrop"];
                    let current_drop_op = GQLOperation::new(
                        &current_drop_query.operation_name,
                        ""
                    ).with_query_hash(&current_drop_query.sha256)
                    .with_variables(serde_json::json!({
                        "channelID": channel_id.to_string()
                    }));
                    
                    let response = self.gql_request(vec![current_drop_op]).await?;
                    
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
                let watching = self.watching_channel.read();
                *watching
            };
            
            if let Some(channel_id) = watching_channel_id {
                if let Some(channel_arc) = self.channels.get(&channel_id) {
                    let channel = channel_arc.lock().await;
                    
                    // Find the campaign we just claimed from and check if it can still earn
                    let campaign = self.inventory.iter().find(|c| c.ends_at == campaign_ends_at);
                    
                    let can_earn = campaign
                        .map(|c| c.can_earn_channel(&channel, false))
                        .unwrap_or(false);
                    
                    if can_earn {
                        debug!("Can still earn on channel {}, restarting watching", channel_id);
                        self.restart_watching();
                    } else {
                        debug!("Cannot earn on channel {} anymore, refetching inventory", channel_id);
                        self.change_state(crate::constants::State::InventoryFetch);
                    }
                } else {
                    // Channel no longer exists, refetch inventory
                    debug!("Watching channel {} no longer exists, refetching inventory", channel_id);
                    self.change_state(crate::constants::State::InventoryFetch);
                }
            } else {
                // Not watching any channel, refetch inventory
                debug!("Not watching any channel after drop claim, refetching inventory");
                self.change_state(crate::constants::State::InventoryFetch);
            }
            
        } else if msg_type == "drop-progress" {
            let current_minutes = data.get("current_progress_min").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
            let required_minutes = data.get("required_progress_min").and_then(|v| v.as_i64()).unwrap_or(0);
            
            // Get the channel we're currently watching for the can_earn check
            let watching_channel_id = {
                let watching = self.watching_channel.read();
                *watching
            };
            
            for campaign in &mut self.inventory {
                // Clone timed_drops to avoid borrow conflict
                let timed_drops_clone = campaign.timed_drops.clone();
                // Clone campaign to avoid borrow conflict when checking can_earn
                let campaign_clone = campaign.clone();
                if let Some(drop) = campaign.timed_drops.get_mut(drop_id) {
                    // Python: if drop.can_earn(channel): drop.update_minutes(current_progress_min)
                    // Check if we can still earn on the watching channel
                    let can_earn = if let Some(ch_id) = watching_channel_id {
                        if let Some(channel_arc) = self.channels.get(&ch_id) {
                            let channel = channel_arc.blocking_lock();
                            campaign_clone.can_earn(Some(&channel))
                        } else {
                            false
                        }
                    } else {
                        false
                    };
                    
                    if can_earn {
                        drop.update_minutes(current_minutes, &timed_drops_clone);
                    }
                    break;
                }
            }
            
            if let Some(channel_id) = watching_channel_id {
                info!("Drop progress: {}/{} minutes for drop {} (channel {})", current_minutes, required_minutes, drop_id, channel_id);
                
                // Update drop progress in memory
                let mut progress_map = self.drop_progress.write();
                let progress = crate::core::channel::DropProgress::new(
                    drop_id.to_string(),
                    channel_id,
                    current_minutes as i64,
                    required_minutes,
                );
                
                // Check if this drop just completed
                let was_complete = progress_map.get(drop_id).map(|p| p.is_complete()).unwrap_or(false);
                let is_now_complete = progress.is_complete();
                
                progress_map.insert(drop_id.to_string(), progress);
                debug!("Updated drop progress tracking for {}", drop_id);
                
                // If drop just completed, log it and trigger channel switch
                if !was_complete && is_now_complete {
                    info!("Drop {} completed on channel {}!", drop_id, channel_id);
                    // Trigger a restart to pick a new channel
                    self.change_state(crate::constants::State::Restart);
                }
            } else {
                debug!("Received drop progress for {} but not watching any channel", drop_id);
            }
        }
        
        Ok(())
    }

    /// Shutdown and cleanup
    pub async fn shutdown(&mut self) -> Result<()> {
        info!("Shutting down Twitch client");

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