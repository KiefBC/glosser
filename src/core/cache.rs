use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{DateTime, Utc};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tracing::{debug, info, warn};

use crate::core::twitch::TwitchClient;

/// Type alias for image hash
pub type ImageHash = String;

/// Type alias for image size (width, height)
pub type ImageSize = (u32, u32);

/// Expiring hash entry
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExpiringHash {
    pub hash: ImageHash,
    pub expires: DateTime<Utc>,
}

/// Image cache database mapping URLs to expiring hashes
pub type Hashes = HashMap<String, ExpiringHash>;

/// Image cache for storing and retrieving images
pub struct ImageCache {
    client: Option<reqwest::Client>,
    cache_path: PathBuf,
    hashes: Arc<Mutex<Hashes>>,
    altered: std::sync::atomic::AtomicBool,
}

impl Default for ImageCache {
    fn default() -> Self {
        Self::open(Self::get_cache_path())
    }
}

impl ImageCache {
    const LIFETIME_DAYS: i64 = 7;

    pub fn new(_twitch: Arc<Mutex<TwitchClient>>) -> Self {
        Self::default()
    }

    fn open(cache_path: PathBuf) -> Self {
        // Create cache directory if it doesn't exist
        if let Err(e) = fs::create_dir_all(&cache_path) {
            warn!("Failed to create cache directory: {}", e);
        }

        let cache_db = cache_path.join("cache.json");
        let mut hashes = Self::load_cache_db(&cache_db);

        // Cleanup expired entries
        let altered = Self::cleanup_expired(&mut hashes, &cache_path);

        Self {
            client: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(6))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .ok(),
            cache_path,
            hashes: Arc::new(Mutex::new(hashes)),
            altered: altered.into(),
        }
    }

    fn get_cache_path() -> PathBuf {
        if let Ok(data_dir) = std::env::var("XDG_DATA_HOME") {
            PathBuf::from(data_dir).join("twitch-miner").join("cache")
        } else if let Ok(home) = std::env::var("HOME") {
            PathBuf::from(home)
                .join(".local")
                .join("share")
                .join("twitch-miner")
                .join("cache")
        } else {
            PathBuf::from("cache")
        }
    }

    fn load_cache_db(path: &Path) -> Hashes {
        if path.exists() {
            match fs::read_to_string(path) {
                Ok(content) => match serde_json::from_str(&content) {
                    Ok(hashes) => {
                        info!("Loaded image cache from {:?}", path);
                        hashes
                    }
                    Err(e) => {
                        debug!("Failed to parse cache database: {}, starting fresh", e);
                        HashMap::new()
                    }
                },
                Err(e) => {
                    debug!("Failed to read cache database: {}, starting fresh", e);
                    HashMap::new()
                }
            }
        } else {
            debug!("Cache database not found at {:?}, starting fresh", path);
            HashMap::new()
        }
    }

    fn is_cache_file(name: &str) -> bool {
        name.strip_suffix(".png")
            .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
    }

    fn cleanup_expired(hashes: &mut Hashes, cache_path: &Path) -> bool {
        let now = Utc::now();
        let mut expired = std::collections::HashSet::new();
        hashes.retain(|_, entry| {
            if now >= entry.expires {
                expired.insert(entry.hash.clone());
                false
            } else {
                true
            }
        });
        let altered = !expired.is_empty();
        for entry in hashes.values() {
            expired.remove(&entry.hash);
        }
        for name in expired {
            if Self::is_cache_file(&name) {
                let _ = fs::remove_file(cache_path.join(name));
            }
        }
        altered
    }

    pub fn save(&mut self, force: bool) -> Result<(), Box<dyn std::error::Error>> {
        if !*self.altered.get_mut() && !force {
            return Ok(());
        }

        let cache_db = self.cache_path.join("cache.json");
        let hashes = self.hashes.lock();
        let content = serde_json::to_string_pretty(&*hashes)?;
        fs::write(&cache_db, content)?;

        *self.altered.get_mut() = false;
        info!("Saved image cache to {:?}", cache_db);
        Ok(())
    }

    fn new_expires(&self) -> DateTime<Utc> {
        Utc::now() + chrono::Duration::days(Self::LIFETIME_DAYS)
    }

    pub async fn get(&self, url: &str) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        match self.download(url).await? {
            Some(path) => Ok(fs::read(path)?),
            None => Ok(Vec::new()),
        }
    }

    pub async fn fetch_path(&self, url: &str) -> Option<PathBuf> {
        self.download(url).await.ok().flatten()
    }

    async fn download(&self, url: &str) -> Result<Option<PathBuf>, Box<dyn std::error::Error>> {
        const LIMIT: usize = 4 * 1024 * 1024;
        let existing = self.hashes.lock().get(url).cloned();
        if let Some(entry) = existing {
            if entry.expires > Utc::now() && Self::is_cache_file(&entry.hash) {
                let path = self.cache_path.join(&entry.hash);
                if path
                    .metadata()
                    .is_ok_and(|m| m.is_file() && (1..=LIMIT as u64).contains(&m.len()))
                {
                    if let Some(hit) = self.hashes.lock().get_mut(url) {
                        hit.expires = self.new_expires();
                        self.altered
                            .store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                    return Ok(Some(path));
                }
            }
        }
        let Some(client) = &self.client else {
            return Ok(None);
        };
        let mut response = client.get(url).send().await?;
        if !response.status().is_success()
            || response.content_length().is_some_and(|n| n > LIMIT as u64)
        {
            return Ok(None);
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            if bytes.len() + chunk.len() > LIMIT {
                return Ok(None);
            }
            bytes.extend_from_slice(&chunk);
        }
        if bytes.is_empty() {
            return Ok(None);
        }
        let hash = self.generate_hash(&bytes);
        let path = self.cache_path.join(&hash);
        fs::write(&path, bytes)?;
        self.hashes.lock().insert(
            url.to_owned(),
            ExpiringHash {
                hash,
                expires: self.new_expires(),
            },
        );
        self.altered
            .store(true, std::sync::atomic::Ordering::Relaxed);
        Ok(Some(path))
    }

    fn generate_hash(&self, data: &[u8]) -> ImageHash {
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        hasher.update(data);
        let result = hasher.finalize();
        format!("{:x}.png", result)
    }

    pub fn clear(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        let mut hashes = self.hashes.lock();
        hashes.clear();

        // Remove all files in cache directory
        if let Ok(entries) = fs::read_dir(&self.cache_path) {
            for entry in entries.flatten() {
                if let Some(filename) = entry.file_name().to_str() {
                    if Self::is_cache_file(filename) {
                        let file_path = entry.path();
                        if let Err(e) = fs::remove_file(file_path) {
                            debug!("Failed to remove cache file: {}", e);
                        }
                    }
                }
            }
        }

        *self.altered.get_mut() = true;
        info!("Cleared image cache");
        Ok(())
    }

    pub fn stats(&self) -> (usize, usize) {
        let hashes = self.hashes.lock();
        let url_count = hashes.len();
        let file_count = fs::read_dir(&self.cache_path)
            .map(|entries| {
                entries
                    .flatten()
                    .filter(|entry| {
                        entry
                            .file_name()
                            .to_str()
                            .map(|name| name.ends_with(".png"))
                            .unwrap_or(false)
                    })
                    .count()
            })
            .unwrap_or(0);
        (url_count, file_count)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::{matchers::method, Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn artwork_survives_reopening_and_rejects_redirects_and_oversized_files() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(wiremock::matchers::path("/cover"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"image"))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(wiremock::matchers::path("/redirect"))
            .respond_with(ResponseTemplate::new(302).insert_header("Location", "/cover"))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(wiremock::matchers::path("/oversized"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![1; 4 * 1024 * 1024 + 1]))
            .mount(&server)
            .await;
        let dir = std::env::temp_dir().join(format!("glosser-art-{}", rand::random::<u64>()));
        let url = format!("{}/cover", server.uri());
        let mut cache = ImageCache::open(dir.clone());
        let path = cache.fetch_path(&url).await.unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"image");
        cache.save(false).unwrap();
        let cache = ImageCache::open(dir.clone());
        assert_eq!(cache.fetch_path(&url).await, Some(path.clone()));
        for name in ["redirect", "oversized"] {
            assert!(cache
                .fetch_path(&format!("{}/{name}", server.uri()))
                .await
                .is_none());
        }
        let unrelated = dir.join("unrelated.png");
        fs::write(&unrelated, b"other").unwrap();
        let mut cache = cache;
        cache.hashes.lock().get_mut(&url).unwrap().expires = Utc::now();
        cache.save(true).unwrap();
        let _reopened = ImageCache::open(dir.clone());
        assert!(!path.exists());
        assert!(unrelated.exists());
        fs::remove_file(unrelated).unwrap();
        fs::remove_file(dir.join("cache.json")).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
