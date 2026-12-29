mod encryption;

use anyhow::{bail, ensure, Context, Result};
use reqwest::cookie::{CookieStore, Jar};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use tracing::info;
use zeroize::Zeroizing;

type Cookies = HashMap<String, Vec<PersistedCookie>>;

/// Serializable cookie for persistence
#[derive(Clone, Serialize, Deserialize)]
pub struct PersistedCookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub path: String,
    pub expires: Option<u64>,
    pub secure: bool,
    pub http_only: bool,
}

/// Custom cookie store that tracks all cookies for persistence
#[derive(Clone, Default)]
pub struct TrackingCookieStore {
    state: Arc<RwLock<Tracked>>,
}

#[derive(Default)]
struct Tracked {
    cookies: Cookies,
    changed: bool,
}

impl TrackingCookieStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get_cookies(&self) -> Cookies {
        self.state.read().unwrap().cookies.clone()
    }

    pub fn add_cookie(&self, cookie: PersistedCookie) {
        let mut state = self.state.write().unwrap();
        state.changed = true;
        let domain_cookies = state.cookies.entry(cookie.domain.clone()).or_default();

        // Remove existing cookie with same name
        domain_cookies.retain(|c| c.name != cookie.name);
        domain_cookies.push(cookie);
    }
}

impl CookieStore for TrackingCookieStore {
    fn set_cookies(
        &self,
        cookies: &mut dyn Iterator<Item = &reqwest::header::HeaderValue>,
        _url: &reqwest::Url,
    ) {
        for cookie_header in cookies {
            if let Ok(cookie_str) = cookie_header.to_str() {
                // Parse cookie string: "name=value; Path=/; Secure; HttpOnly"
                let mut parts = cookie_str.split(';');
                if let Some(name_value) = parts.next() {
                    if let Some((name, value)) = name_value.split_once('=') {
                        let domain = _url.host_str().unwrap_or("").to_string();
                        self.add_cookie(PersistedCookie {
                            name: name.to_string(),
                            value: value.to_string(),
                            domain,
                            path: "/".to_string(),
                            expires: None,
                            secure: cookie_str.contains("Secure"),
                            http_only: cookie_str.contains("HttpOnly"),
                        });
                    }
                }
            }
        }
    }

    fn cookies(&self, url: &reqwest::Url) -> Option<reqwest::header::HeaderValue> {
        let store = self.state.read().unwrap();
        let domain = url.host_str()?;

        if let Some(domain_cookies) = store.cookies.get(domain) {
            let cookie_strings: Vec<String> = domain_cookies
                .iter()
                .map(|c| {
                    let mut cookie_str = format!("{}={}", c.name, c.value);
                    cookie_str.push_str(&format!("; Path={}", c.path));

                    if c.secure {
                        cookie_str.push_str("; Secure");
                    }
                    if c.http_only {
                        cookie_str.push_str("; HttpOnly");
                    }

                    if let Some(expires) = c.expires {
                        cookie_str.push_str(&format!("; Expires={}", expires));
                    }

                    cookie_str
                })
                .collect();

            if !cookie_strings.is_empty() {
                return reqwest::header::HeaderValue::from_str(&cookie_strings.join(", ")).ok();
            }
        }

        None
    }
}

/// The key always belongs to the user profile, independently of the session path.
pub struct CookieStorage {
    path: PathBuf,
    key_path: Option<PathBuf>,
}

impl CookieStorage {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            key_path: crate::paths::session_key(),
        }
    }

    #[cfg(any(windows, test))]
    pub(crate) fn with_key_path(path: PathBuf, key: PathBuf) -> Self {
        Self {
            path,
            key_path: Some(key),
        }
    }

    fn key_path(&self) -> Result<&Path> {
        let path = self
            .key_path
            .as_deref()
            .context("No local session key directory")?;
        ensure!(
            path != self.path,
            "Session and encryption key paths must differ"
        );
        Ok(path)
    }

    fn read(path: &Path) -> Result<Option<Zeroizing<Vec<u8>>>> {
        let meta = match fs::symlink_metadata(path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        ensure!(meta.is_file(), "Expected a regular session file");
        Ok(Some(Zeroizing::new(fs::read(path)?)))
    }

    fn parse(bytes: &[u8]) -> Result<Cookies> {
        // A serde error can include part of the user's input.
        serde_json::from_slice(bytes).map_err(|_| anyhow::anyhow!("Invalid saved login data"))
    }

    /// Only retire the old login after reading back an authenticated copy.
    pub(crate) fn migrate_from(&self, previous: &Path) -> Result<()> {
        ensure!(
            previous != self.path,
            "Legacy and encrypted sessions must differ"
        );
        let Some(original) = Self::read(previous)? else {
            return Ok(());
        };
        let key = self.key_path()?;
        // A newer login or an explicit sign-out in the destination always wins.
        // Only finish a previously interrupted import if both copies match.
        let existing = Self::read(&self.path)?;
        let decrypted;
        let plaintext = if encryption::encrypted(&original) {
            decrypted = match encryption::decrypt(key, &original) {
                Err(_) if existing.is_some() => return Ok(()),
                result => result?,
            };
            &decrypted
        } else {
            &original
        };
        if let Some(stored) = existing {
            match encryption::decrypt(key, &stored) {
                Ok(copy) if &copy == plaintext => (),
                _ => return Ok(()),
            }
        } else {
            Self::parse(plaintext)?;
            let sealed = encryption::encrypt(key, plaintext)?;
            let directory = self.path.parent().context("Missing session directory")?;
            fs::create_dir_all(directory)?;
            let mut temp = tempfile::NamedTempFile::new_in(directory)?;
            temp.write_all(&sealed)?;
            temp.as_file().sync_all()?;
            temp.persist_noclobber(&self.path)
                .context("Could not install encrypted login")?;
            let stored = Self::read(&self.path)?.context("Missing encrypted login")?;
            ensure!(
                &encryption::decrypt(key, &stored)? == plaintext,
                "Could not verify the encrypted login"
            );
        }
        ensure!(
            Self::read(previous)?.as_deref() == Some(&*original),
            "The old login changed during migration"
        );
        fs::remove_file(previous).context("Could not remove the old login file")
    }

    /// Load cookies from file into a jar
    pub fn load_into_jar(&self, jar: &Arc<Jar>) -> Result<()> {
        let cookies = self.load_cookies()?;
        let mut loaded_count = 0;
        for (domain, domain_cookies) in cookies {
            for cookie_data in domain_cookies {
                // Build cookie string
                let mut cookie_str = format!("{}={}", cookie_data.name, cookie_data.value);

                // Add path
                cookie_str.push_str(&format!("; Path={}", cookie_data.path));

                // Add secure/http_only flags
                if cookie_data.secure {
                    cookie_str.push_str("; Secure");
                }
                if cookie_data.http_only {
                    cookie_str.push_str("; HttpOnly");
                }

                // Add expiration
                if let Some(expires) = cookie_data.expires {
                    cookie_str.push_str(&format!("; Expires={}", expires));
                }

                // Add to jar
                let url = format!(
                    "{}://{}{}",
                    if cookie_data.secure { "https" } else { "http" },
                    domain,
                    cookie_data.path
                );

                if let Ok(parsed_url) = url.parse::<reqwest::Url>() {
                    jar.add_cookie_str(&cookie_str, &parsed_url);
                    loaded_count += 1;
                }
            }
        }

        info!("Loaded {} cookies from {:?}", loaded_count, self.path);
        Ok(())
    }

    /// Load cookies from file into a tracking store
    pub fn load_into_tracking_store(&self, store: &Arc<TrackingCookieStore>) -> Result<usize> {
        let cookies = self.load_cookies()?;
        let loaded_count = cookies.values().map(Vec::len).sum();
        *store.state.write().unwrap() = Tracked {
            cookies,
            changed: false,
        };
        Ok(loaded_count)
    }

    pub fn save_from_tracking_store(&self, store: &TrackingCookieStore) -> Result<()> {
        // Never write an unchanged snapshot at shutdown. It may predate a
        // sign-out or a successful login in another instance.
        let cookies = {
            let mut state = store.state.write().unwrap();
            if !state.changed {
                return Ok(());
            }
            state.changed = false;
            state.cookies.clone()
        };
        if let Err(error) = self.save_cookies(&cookies) {
            store.state.write().unwrap().changed = true;
            return Err(error);
        }
        Ok(())
    }

    pub fn save_cookies(&self, cookies: &Cookies) -> Result<()> {
        let plaintext = Zeroizing::new(serde_json::to_vec(cookies)?);
        let protected = encryption::encrypt(self.key_path()?, &plaintext)?;
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        crate::utils::write_private(&self.path, &protected)
            .context("Failed to write encrypted login")
    }

    pub fn load_cookies(&self) -> Result<Cookies> {
        let Some(bytes) = Self::read(&self.path)? else {
            return Ok(Cookies::new());
        };
        if encryption::encrypted(&bytes) {
            return Self::parse(&encryption::decrypt(self.key_path()?, &bytes)?);
        }
        if self
            .path
            .file_name()
            .is_some_and(|name| name == "session.enc")
        {
            bail!("Unexpected unencrypted session");
        }
        // A custom --cookies path may still contain the old JSON format.
        let cookies = Self::parse(&bytes)?;
        self.save_cookies(&cookies)?;
        Ok(cookies)
    }

    /// A login copied from a different profile is replaceable only after
    /// the user has completed a fresh sign-in. Other read errors are fatal.
    fn load_for_sign_in(&self) -> Result<Cookies> {
        match self.load_cookies() {
            Err(error) if error.is::<encryption::Locked>() => Ok(Cookies::new()),
            result => result,
        }
    }

    /// Replace the Twitch identity only after verification, or clear it on sign-out.
    pub fn replace_login(&self, session: Option<(&str, i64)>) -> Result<()> {
        let mut cookies = if session.is_some() {
            self.load_for_sign_in()?
        } else {
            self.load_cookies()?
        };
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
        self.save_cookies(&cookies)
    }

    /// Get a specific cookie value by name (searching all domains)
    pub fn get_cookie(&self, name: &str) -> Option<String> {
        self.load_cookies()
            .ok()?
            .into_values()
            .flatten()
            .find(|cookie| cookie.name == name)
            .map(|cookie| cookie.value)
    }

    /// Save a single cookie value
    pub fn save_cookie(&self, name: &str, value: &str, domain: &str) -> Result<()> {
        let mut cookies = if name == "auth-token" {
            self.load_for_sign_in()?
        } else {
            self.load_cookies()?
        };

        let entry = cookies.entry(domain.to_string()).or_default();

        // Check if cookie already exists for this domain
        if let Some(existing) = entry.iter_mut().find(|c| c.name == name) {
            existing.value = value.to_string();
        } else {
            entry.push(PersistedCookie {
                name: name.to_string(),
                value: value.to_string(),
                domain: domain.to_string(),
                path: "/".to_string(),
                expires: None,
                secure: true,
                http_only: false,
            });
        }

        self.save_cookies(&cookies)?;
        info!("Saved cookie '{}' to domain '{}'", name, domain);
        Ok(())
    }
}

#[cfg(test)]
mod tests;
