#[cfg(any(target_os = "macos", target_os = "linux"))]
mod browser;

use crate::{Glosser, Inventory, Miner};
use gpui::{AppContext, Context, Entity, Window};
use gpui_component::input::{InputEvent, InputState};
use std::{
    path::Path,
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
const COOKIES: &str = "./cookies";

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
        } else if CookieStorage::new(COOKIES.into())
            .get_cookie("auth-token")
            .is_some()
        {
            Self::Saved
        } else {
            Self::SignedOut
        }
    }

    pub fn sign_out(&mut self) -> Result<()> {
        if *self == Self::Saved {
            store(Path::new(COOKIES), None)?;
        }
        *self = Self::SignedOut;
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq)]
enum LoginRoute {
    Environment,
    DefaultBrowser,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    Dedicated,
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
            .map_err(|_| "Could not open your browser. Try again.")
    }

    pub fn check(&self, address: &str) -> Result<String> {
        if self.started.elapsed() >= LOGIN_LIMIT {
            return Err(EXPIRED);
        }
        callback(address, &self.state)
    }

    #[cfg(any(target_os = "macos", target_os = "linux", test))]
    fn redirect(&self, address: &str) -> Option<Result<String>> {
        if self.started.elapsed() >= LOGIN_LIMIT {
            return Some(Err(EXPIRED));
        }
        let url = return_url(address).ok()?;
        if url.query_pairs().any(|(key, _)| key == "error") {
            let mut states = url.query_pairs().filter(|(k, _)| k == "state");
            return (states.next()?.1 == self.state && states.next().is_none())
                .then_some(Err(DENIED));
        }
        checked_token(&url, &self.state).ok().map(Ok)
    }
}

fn return_url(address: &str) -> Result<Url> {
    let url = Url::parse(address.trim()).map_err(|_| INVALID)?;
    if url.origin().ascii_serialization() != "https://www.twitch.tv"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
    {
        return Err(INVALID);
    }
    Ok(url)
}

fn callback(address: &str, state: &str) -> Result<String> {
    checked_token(&return_url(address)?, state)
}

fn checked_token(url: &Url, state: &str) -> Result<String> {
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
        store(Path::new(COOKIES), Some((&self.0, self.1)))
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
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    Browser {
        _worker: browser::Worker,
        _completion: gpui::Task<()>,
    },
    Login {
        login: Login,
        input: Entity<InputState>,
        error: Option<&'static str>,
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
    fn can_open_account_panel(&self) -> bool {
        !self.closing
            && !self.inventory.loading
            && self.editor.is_none()
            && matches!(self.panel, None | Some(Panel::Failed(_)))
    }

    pub fn account_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.source != Source::SignedOut {
            if !self.can_open_account_panel() {
                return;
            }
            self.focus.focus(window);
            self.panel = Some(Panel::Confirm(None));
            cx.notify();
        } else {
            self.start_login(LoginRoute::primary(Source::detect()), window, cx);
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub fn automatic_login(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.start_login(LoginRoute::Dedicated, window, cx);
    }

    fn start_login(&mut self, route: LoginRoute, window: &mut Window, cx: &mut Context<Self>) {
        if self.source != Source::SignedOut || !self.can_open_account_panel() {
            return;
        }
        self.focus.focus(window);
        match route {
            LoginRoute::Environment => {
                self.panel = None;
                self.source = Source::Environment;
                self.refresh(cx);
            }
            LoginRoute::DefaultBrowser => self.manual_login(window, cx),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            LoginRoute::Dedicated => {
                self.panel = Some(self.browser_login(cx).unwrap_or_else(Panel::Failed));
                cx.notify();
            }
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn browser_login(&self, cx: &mut Context<Self>) -> Result<Panel> {
        let (worker, result) = browser::Worker::start()?;
        let completion = cx.spawn(async move |this, cx| {
            let outcome = result
                .await
                .unwrap_or(Err("The sign-in window stopped unexpectedly."));
            let _ = this.update(cx, |this, cx| {
                if this.closing || !matches!(this.panel, Some(Panel::Browser { .. })) {
                    return;
                }
                match outcome {
                    Ok(access) => this.verify_login(access, cx),
                    Err(message) => {
                        this.panel = Some(Panel::Failed(message));
                        cx.notify();
                    }
                }
            });
        });
        Ok(Panel::Browser {
            _worker: worker,
            _completion: completion,
        })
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
        });
        cx.notify();
    }

    pub fn submit_login(&mut self, cx: &mut Context<Self>) {
        let Some(Panel::Login {
            login,
            input,
            error,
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
