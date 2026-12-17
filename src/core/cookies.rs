use anyhow::{Context, Result};
use reqwest::cookie::{Jar, CookieStore};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use tracing::{debug, info};

/// Serializable cookie for persistence
#[derive(Debug, Clone, Serialize, Deserialize)]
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
#[derive(Debug, Clone)]
pub struct TrackingCookieStore {
    cookies: Arc<RwLock<HashMap<String, Vec<PersistedCookie>>>>,
}

impl TrackingCookieStore {
    pub fn new() -> Self {
        Self {
            cookies: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub fn get_cookies(&self) -> HashMap<String, Vec<PersistedCookie>> {
        self.cookies.read().unwrap().clone()
    }

    pub fn add_cookie(&self, cookie: PersistedCookie) {
        let mut cookies = self.cookies.write().unwrap();
        let domain_cookies = cookies.entry(cookie.domain.clone()).or_default();
        
        // Remove existing cookie with same name
        domain_cookies.retain(|c| c.name != cookie.name);
        domain_cookies.push(cookie);
    }
}

impl CookieStore for TrackingCookieStore {
    fn set_cookies(&self, cookies: &mut dyn Iterator<Item = &reqwest::header::HeaderValue>, _url: &reqwest::Url) {
        let mut store = self.cookies.write().unwrap();
        
        for cookie_header in cookies {
            if let Ok(cookie_str) = cookie_header.to_str() {
                // Parse cookie string: "name=value; Path=/; Secure; HttpOnly"
                let mut parts = cookie_str.split(';');
                if let Some(name_value) = parts.next() {
                    if let Some((name, value)) = name_value.split_once('=') {
                        let domain = _url.host_str().unwrap_or("").to_string();
                        let domain_cookies = store.entry(domain.clone()).or_default();
                        
                        // Remove existing cookie with same name
                        domain_cookies.retain(|c| c.name != name);
                        
                        domain_cookies.push(PersistedCookie {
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
        let store = self.cookies.read().unwrap();
        let domain = url.host_str()?;
        
        if let Some(domain_cookies) = store.get(domain) {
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

/// Cookie storage manager
pub struct CookieStorage {
    path: std::path::PathBuf,
}

impl CookieStorage {
    pub fn new(path: std::path::PathBuf) -> Self {
        Self { path }
    }

    /// Load cookies from file into a jar
    pub fn load_into_jar(&self, jar: &Arc<Jar>) -> Result<()> {
        if !self.path.exists() {
            debug!("Cookie file does not exist: {:?}", self.path);
            return Ok(());
        }

        let content = std::fs::read_to_string(&self.path)
            .context("Failed to read cookie file")?;

        let cookies: HashMap<String, Vec<PersistedCookie>> = serde_json::from_str(&content)
            .context("Failed to parse cookie file")?;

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
                let url = format!("{}://{}{}", 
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
        if !self.path.exists() {
            debug!("Cookie file does not exist: {:?}", self.path);
            return Ok(0);
        }

        let content = std::fs::read_to_string(&self.path)
            .context("Failed to read cookie file")?;

        let cookies: HashMap<String, Vec<PersistedCookie>> = serde_json::from_str(&content)
            .context("Failed to parse cookie file")?;

        let mut loaded_count = 0;
        for (_domain, domain_cookies) in cookies {
            for cookie_data in domain_cookies {
                store.add_cookie(cookie_data);
                loaded_count += 1;
            }
        }

        info!("Loaded {} cookies into tracking store from {:?}", loaded_count, self.path);
        Ok(loaded_count)
    }

    /// Save cookies from jar to file
    pub fn save_from_jar(&self, _jar: &Arc<Jar>) -> Result<()> {
        // For now, we'll use the tracking store approach
        // This is a placeholder - in practice, you'd extract cookies from the jar
        // or use the TrackingCookieStore instead
        
        let cookies: HashMap<String, Vec<PersistedCookie>> = HashMap::new();
        
        let content = serde_json::to_string_pretty(&cookies)
            .context("Failed to serialize cookies")?;

        // Create parent directory if it doesn't exist
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)
                .context("Failed to create cookie directory")?;
        }

        crate::utils::write_private(&self.path, content.as_bytes())
            .context("Failed to write cookie file")?;

        info!("Saved cookies to {:?}", self.path);
        Ok(())
    }

    /// Save cookies from tracking store
    pub fn save_from_tracking_store(&self, store: &TrackingCookieStore) -> Result<()> {
        let cookies = store.get_cookies();
        self.save_cookies(&cookies)
    }

    /// Save specific cookies (for manual tracking)
    pub fn save_cookies(&self, cookies: &HashMap<String, Vec<PersistedCookie>>) -> Result<()> {
        let content = serde_json::to_string_pretty(cookies)
            .context("Failed to serialize cookies")?;

        // Create parent directory if it doesn't exist
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)
                .context("Failed to create cookie directory")?;
        }

        crate::utils::write_private(&self.path, content.as_bytes())
            .context("Failed to write cookie file")?;

        info!("Saved {} cookie domains to {:?}", cookies.len(), self.path);
        Ok(())
    }

    /// Load specific cookies
    pub fn load_cookies(&self) -> Result<HashMap<String, Vec<PersistedCookie>>> {
        if !self.path.exists() {
            debug!("Cookie file does not exist: {:?}", self.path);
            return Ok(HashMap::new());
        }

        let content = std::fs::read_to_string(&self.path)
            .context("Failed to read cookie file")?;

        let cookies: HashMap<String, Vec<PersistedCookie>> = serde_json::from_str(&content)
            .context("Failed to parse cookie file")?;

        info!("Loaded {} cookie domains from {:?}", cookies.len(), self.path);
        Ok(cookies)
    }

    /// Get a specific cookie value by name (searching all domains)
    pub fn get_cookie(&self, name: &str) -> Option<String> {
        let cookies = self.load_cookies().ok()?;
        for domain_cookies in cookies.values() {
            for cookie in domain_cookies {
                if cookie.name == name {
                    return Some(cookie.value.clone());
                }
            }
        }
        None
    }

    /// Save a single cookie value
    pub fn save_cookie(&self, name: &str, value: &str, domain: &str) -> Result<()> {
        let mut cookies = self.load_cookies().unwrap_or_default();
        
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
