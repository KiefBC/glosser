#[cfg(any(target_os = "macos", test))]
use crate::APP_NAME;
use crate::{Glosser, Inventory, Miner};
use gpui::{AppContext, Context, Entity, Window};
use gpui_component::input::{InputEvent, InputState};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use twitch_miner::{
    constants::client_type,
    core::cookies::{CookieStorage, PersistedCookie},
    settings::Settings,
    utils::{create_nonce, CHARS_HEX_LOWER},
};
use url::Url;

type Result<T> = std::result::Result<T, &'static str>;
const DENIED: &str = "Twitch did not authorize sign-in. You can try again.";
const EXPIRED: &str = "Sign-in expired. Open Twitch again for a fresh link.";
const LOGIN_LIMIT: Duration = Duration::from_secs(300);
const INVALID: &str = "Paste the complete return URL from this Twitch sign-in.";
const VERIFY: &str = "Twitch could not verify this sign-in. Please try again.";

#[cfg(any(target_os = "macos", test))]
fn session_path(executable: &Path, home: Option<&Path>) -> Result<PathBuf> {
    let bundled = executable
        .parent()
        .filter(|dir| dir.ends_with("Contents/MacOS"))
        .and_then(|dir| dir.ancestors().nth(2))
        .and_then(Path::extension)
        .is_some_and(|ext| ext == "app");
    if !bundled {
        return Ok("./cookies".into());
    }
    let home = home
        .filter(|path| path.is_absolute())
        .ok_or("Could not locate your home directory.")?;
    let support = home.join("Library/Application Support");
    let directory = support.join(APP_NAME);
    let current = directory.join("cookies");
    // A signed-out session is authoritative too. Never restore an older login over it.
    if current
        .try_exists()
        .map_err(|_| "Could not check the saved session.")?
    {
        return Ok(current);
    }

    // Move the original file so its private permissions survive the rename.
    let previous = support.join(format!("Twitch {APP_NAME}")).join("cookies");
    if previous.is_file() {
        std::fs::create_dir_all(&directory)
            .and_then(|_| std::fs::rename(previous, &current))
            .map_err(|_| "Could not move the saved session to Glosser.")?;
    }
    Ok(current)
}

#[cfg(not(target_os = "macos"))]
pub fn cookies_path() -> Result<PathBuf> {
    twitch_miner::paths::default_cookies_path().ok_or("Could not locate your user data directory.")
}

#[cfg(target_os = "macos")]
pub fn cookies_path() -> Result<PathBuf> {
    let executable = std::env::current_exe().map_err(|_| "Could not locate the application.")?;
    session_path(&executable, std::env::home_dir().as_deref())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Saved,
    Environment,
    SignedOut,
}

impl Source {
    pub fn detect() -> Self {
        if std::env::var("TWITCH_AUTH_TOKEN").is_ok() {
            Self::Environment
        } else if cookies_path()
            .ok()
            .and_then(|path| CookieStorage::new(path).get_cookie("auth-token"))
            .is_some()
        {
            Self::Saved
        } else {
            Self::SignedOut
        }
    }

    pub fn sign_out(&mut self) -> Result<()> {
        if *self == Self::Saved {
            store(&cookies_path()?, None)?;
        }
        *self = Self::SignedOut;
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq)]
enum LoginRoute {
    Environment,
    DefaultBrowser,
}

impl LoginRoute {
    fn primary(detected: Source) -> Self {
        if detected == Source::Environment {
            Self::Environment
        } else {
            Self::DefaultBrowser
        }
    }
}

pub struct Login {
    state: String,
    started: Instant,
}

impl Login {
    pub fn new() -> Self {
        Self {
            state: create_nonce(CHARS_HEX_LOWER, 32),
            started: Instant::now(),
        }
    }

    fn authorize_url(&self) -> Url {
        let mut url = Url::parse("https://id.twitch.tv/oauth2/authorize").unwrap();
        url.query_pairs_mut()
            .append_pair("client_id", &client_type::android_app().client_id)
            .append_pair("redirect_uri", "https://www.twitch.tv/")
            .append_pair("response_type", "token")
            .append_pair("scope", "")
            .append_pair("force_verify", "true")
            .append_pair("state", &self.state);
        url
    }

    pub fn open(&self) -> Result<()> {
        webbrowser::open(self.authorize_url().as_str())
            .map_err(|_| "Could not open your browser. Copy the link and open it manually.")
    }

    fn link_for_copy(&mut self) -> Url {
        // Preserve a pending browser request unless its return URL has expired.
        if self.started.elapsed() >= LOGIN_LIMIT {
            *self = Self::new();
        }
        self.authorize_url()
    }

    pub fn check(&self, address: &str) -> Result<String> {
        if self.started.elapsed() >= LOGIN_LIMIT {
            return Err(EXPIRED);
        }
        callback(address, &self.state)
    }
}

fn callback(address: &str, state: &str) -> Result<String> {
    let url = Url::parse(address.trim()).map_err(|_| INVALID)?;
    if url.origin().ascii_serialization() != "https://www.twitch.tv"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
    {
        return Err(INVALID);
    }
    if url.query_pairs().any(|(key, _)| key == "error") {
        let mut states = url.query_pairs().filter(|(key, _)| key == "state");
        if states.next().is_some_and(|(_, value)| value == state) && states.next().is_none() {
            return Err(DENIED);
        }
        return Err(INVALID);
    }
    let mut token = None;
    let mut received = None;
    for (key, value) in url::form_urlencoded::parse(url.fragment().ok_or(INVALID)?.as_bytes()) {
        match key.as_ref() {
            "access_token" if token.is_none() => token = Some(value),
            "state" if received.is_none() => received = Some(value),
            "access_token" | "state" => return Err(INVALID),
            _ => {}
        }
    }
    if received.as_deref() != Some(state) {
        return Err(INVALID);
    }
    token
        .filter(|t| {
            !t.is_empty()
                && t.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
        })
        .map(|t| t.into_owned())
        .ok_or(INVALID)
}

async fn verify(client: &reqwest::Client, endpoint: &str, access: &str) -> Result<i64> {
    let response = client
        .get(endpoint)
        .header("Authorization", format!("OAuth {access}"))
        .send()
        .await
        .map_err(|_| VERIFY)?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(VERIFY);
    }
    let body: serde_json::Value = response.json().await.map_err(|_| VERIFY)?;
    if body["client_id"] != client_type::android_app().client_id {
        return Err(VERIFY);
    }
    body["user_id"]
        .as_str()
        .and_then(|id| id.parse().ok())
        .filter(|id| *id > 0)
        .ok_or(VERIFY)
}

pub struct Verified(String, i64);

impl Verified {
    pub fn save(self) -> Result<()> {
        store(&cookies_path()?, Some((&self.0, self.1)))
    }
}

pub fn validate(access: String, settings: Settings) -> Result<Verified> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| VERIFY)?;
    let result = runtime.block_on(async {
        let mut builder = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none());
        if let Some(proxy) = settings.proxy().filter(|p| !p.is_empty()) {
            builder = builder
                .proxy(reqwest::Proxy::all(proxy).map_err(|_| "Check your proxy in Settings.")?);
        }
        let client = builder.build().map_err(|_| VERIFY)?;
        let id = verify(&client, "https://id.twitch.tv/oauth2/validate", &access).await?;
        Ok(Verified(access, id))
    });
    runtime.shutdown_timeout(Duration::from_secs(1));
    result
}

fn store(path: &Path, session: Option<(&str, i64)>) -> Result<()> {
    let storage = CookieStorage::new(path.into());
    let mut cookies = storage
        .load_cookies()
        .map_err(|_| "Could not read the saved session.")?;
    for list in cookies.values_mut() {
        list.retain(|cookie| !matches!(cookie.name.as_str(), "auth-token" | "persistent"));
    }
    cookies.retain(|_, list| !list.is_empty());
    if let Some((token, user)) = session {
        let domain = "www.twitch.tv";
        let list = cookies.entry(domain.into()).or_default();
        for (name, value) in [
            ("auth-token", token.to_owned()),
            ("persistent", user.to_string()),
        ] {
            list.push(PersistedCookie {
                name: name.into(),
                value,
                domain: domain.into(),
                path: "/".into(),
                expires: None,
                secure: true,
                http_only: true,
            });
        }
    }
    storage
        .save_cookies(&cookies)
        .map_err(|_| "Could not update the local Twitch session.")
}

pub enum Panel {
    Login {
        login: Login,
        input: Entity<InputState>,
        error: Option<&'static str>,
        copied: bool,
    },
    Verifying,
    Failed(&'static str),
    Confirm(Option<&'static str>),
    SigningOut,
}

impl Panel {
    pub fn cancellable(&self) -> bool {
        !matches!(self, Self::Verifying | Self::SigningOut)
    }
}

impl Glosser {
    pub fn account_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing
            || self.inventory.loading
            || self.editor.is_some()
            || !matches!(self.panel, None | Some(Panel::Failed(_)))
        {
            return;
        }
        self.focus.focus(window);
        if self.source != Source::SignedOut {
            self.panel = Some(Panel::Confirm(None));
            cx.notify();
            return;
        }
        match LoginRoute::primary(Source::detect()) {
            LoginRoute::Environment => {
                self.panel = None;
                self.source = Source::Environment;
                self.refresh(cx);
            }
            LoginRoute::DefaultBrowser => self.manual_login(window, cx),
        }
    }

    pub fn manual_login(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.source != Source::SignedOut || self.closing {
            return;
        }
        self.panel = None;
        let login = Login::new();
        let error = login.open().err();
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("Paste the full Twitch return URL")
        });
        cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.submit_login(cx);
            }
        })
        .detach();
        input.update(cx, |state, cx| state.focus(window, cx));
        self.panel = Some(Panel::Login {
            login,
            input,
            error,
            copied: false,
        });
        cx.notify();
    }

    pub fn copy_login_link(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Panel::Login {
            login,
            error,
            copied,
            ..
        }) = &mut self.panel
        {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                login.link_for_copy().into(),
            ));
            *copied = true;
            *error = None;
            cx.notify();
        }
    }

    pub fn submit_login(&mut self, cx: &mut Context<Self>) {
        let Some(Panel::Login {
            login,
            input,
            error,
            ..
        }) = &mut self.panel
        else {
            return;
        };
        let access = match login.check(&input.read(cx).value()) {
            Err(message) => {
                *error = Some(message);
                cx.notify();
                return;
            }
            Ok(token) => token,
        };
        self.verify_login(access, cx);
    }

    fn verify_login(&mut self, access: String, cx: &mut Context<Self>) {
        self.panel = Some(Panel::Verifying);
        cx.notify();
        let settings = self.settings.clone();
        let task = cx.background_spawn(async move { validate(access, settings) });
        cx.spawn(async move |this, cx| {
            let checked = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.closing || !matches!(this.panel, Some(Panel::Verifying)) {
                    return;
                }
                match checked.and_then(Verified::save) {
                    Ok(()) => {
                        this.source = Source::Saved;
                        this.panel = None;
                        this.refresh(cx);
                    }
                    Err(message) => this.panel = Some(Panel::Failed(message)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn sign_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.panel, Some(Panel::Confirm(_))) {
            return;
        }
        self.search
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.history_search
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.panel = Some(Panel::SigningOut);
        if self.miner.request_close() {
            self.finish_sign_out();
        }
        cx.notify();
    }

    pub fn finish_sign_out(&mut self) {
        match self.source.sign_out() {
            Ok(()) => {
                self.panel = None;
                self.inventory = Inventory::default();
                self.monitor = Default::default();
                self.inventory.set_exclusions(self.settings.exclude());
                self.miner = Miner::Stopped;
                self.reveal_selection();
            }
            Err(message) => self.panel = Some(Panel::Confirm(Some(message))),
        }
    }
}

#[cfg(test)]
mod tests;
