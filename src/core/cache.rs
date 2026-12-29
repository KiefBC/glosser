use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::{fs, io};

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
    cache_path: Option<PathBuf>,
    hashes: Arc<Mutex<Hashes>>,
    altered: std::sync::atomic::AtomicBool,
}

impl Default for ImageCache {
    fn default() -> Self {
        match crate::paths::data_dir() {
            Some(dir) => Self::open(dir.join("cache")),
            None => Self {
                client: None,
                cache_path: None,
                hashes: Default::default(),
                altered: false.into(),
            },
        }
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
        let mut hashes = if cache_path.is_symlink() || cache_db.is_symlink() {
            HashMap::new()
        } else {
            Self::load_cache_db(&cache_db)
        };

        // Cleanup expired entries
        let altered = Self::cleanup_expired(&mut hashes, &cache_path);

        Self {
            client: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(6))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .ok(),
            cache_path: Some(cache_path),
            hashes: Arc::new(Mutex::new(hashes)),
            altered: altered.into(),
        }
    }

    fn directory(&self) -> io::Result<&Path> {
        self.cache_path
            .as_deref()
            .ok_or_else(|| io::Error::other("No user cache directory"))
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

    pub(crate) fn is_cache_file(name: &str) -> bool {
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

        let cache_db = self.directory()?.join("cache.json");
        let content = serde_json::to_string_pretty(&*self.hashes.lock())?;
        self.write_file(&cache_db, content.as_bytes())?;

        *self.altered.get_mut() = false;
        info!("Saved image cache to {:?}", cache_db);
        Ok(())
    }

    // A skipped symlink must not become a write target when images are fetched again.
    fn write_file(&self, path: &Path, data: &[u8]) -> io::Result<()> {
        if self.directory()?.is_symlink() || path.is_symlink() {
            return Err(io::Error::other(
                "Cannot write image cache through a symlink",
            ));
        }
        fs::write(path, data)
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
                let path = self.directory()?.join(&entry.hash);
                if path
                    .symlink_metadata()
                    .is_ok_and(|m| m.is_file() && (1..=LIMIT as u64).contains(&m.len()))
                {
                    // A dirty entry rewrites the entire index after the artwork batch.
                    // Coalesce repeat views within a minute of a seven-day renewal.
                    let expires = self.new_expires();
                    if expires - entry.expires >= chrono::Duration::minutes(1) {
                        if let Some(hit) = self.hashes.lock().get_mut(url) {
                            hit.expires = expires;
                            self.altered
                                .store(true, std::sync::atomic::Ordering::Relaxed);
                        }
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
        let path = self.directory()?.join(&hash);
        self.write_file(&path, &bytes)?;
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
        self.clear_images()?;
        Ok(())
    }

    /// Remove cached artwork and its index, returning the number of image files removed.
    pub fn clear_images(&mut self) -> io::Result<usize> {
        self.hashes.lock().clear();
        *self.altered.get_mut() = false;

        // Never follow a cache directory symlink or trust paths from the JSON index.
        let directory = self.directory()?;
        match directory.symlink_metadata() {
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(0),
            Err(err) => return Err(err),
            Ok(meta) if !meta.is_dir() => {
                return Err(io::Error::other("Expected an image cache directory"));
            }
            _ => {}
        }

        let mut removed = 0;
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let name = entry.file_name();
            let image = name.to_str().is_some_and(Self::is_cache_file);
            if (image || name == "cache.json") && entry.file_type()?.is_file() {
                fs::remove_file(entry.path())?;
                if image {
                    removed += 1;
                }
            }
        }
        Ok(removed)
    }

    pub fn stats(&self) -> (usize, usize) {
        let url_count = self.hashes.lock().len();
        let file_count = self
            .directory()
            .and_then(fs::read_dir)
            .map(|entries| {
                entries
                    .flatten()
                    .filter(|entry| {
                        entry.file_name().to_str().is_some_and(Self::is_cache_file)
                            && entry.file_type().is_ok_and(|kind| kind.is_file())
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

    #[test]
    fn clear_removes_indexed_and_orphaned_images_only() {
        let dir = std::env::temp_dir().join(format!("glosser-art-{}", rand::random::<u64>()));
        let mut cache = ImageCache::open(dir.clone());
        let indexed = cache.generate_hash(b"indexed");
        let orphan = cache.generate_hash(b"orphan");
        for name in [&indexed, &orphan] {
            fs::write(dir.join(name), b"image").unwrap();
        }
        let keep = ["unrelated.png", "cookies", "settings.json"];
        for name in keep {
            fs::write(dir.join(name), b"keep").unwrap();
        }
        let subdir = dir.join(cache.generate_hash(b"folder"));
        fs::create_dir(&subdir).unwrap();
        let mut hashes = cache.hashes.lock();
        for hash in [indexed.clone(), "../settings.json".to_string()] {
            hashes.insert(
                hash.clone(),
                ExpiringHash {
                    hash,
                    expires: cache.new_expires(),
                },
            );
        }
        drop(hashes);
        cache.save(true).unwrap();
        assert_eq!(cache.stats(), (2, 2));
        assert_eq!(cache.clear_images().unwrap(), 2);
        cache.save(false).unwrap();
        assert!(!dir.join("cache.json").exists());
        assert!(!dir.join(indexed).exists());
        assert!(!dir.join(orphan).exists());
        assert_eq!(cache.stats(), (0, 0));
        assert_eq!(cache.clear_images().unwrap(), 0);
        assert_eq!(ImageCache::open(dir.clone()).stats(), (0, 0));
        for name in keep {
            assert_eq!(fs::read(dir.join(name)).unwrap(), b"keep");
            fs::remove_file(dir.join(name)).unwrap();
        }
        fs::remove_dir(subdir).unwrap();
        fs::remove_dir(dir).unwrap();
        assert_eq!(cache.clear_images().unwrap(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn clear_never_traverses_a_symlink() {
        use std::os::unix::fs::symlink;

        let dir = std::env::temp_dir().join(format!("glosser-art-{}", rand::random::<u64>()));
        let root = dir.join("cache");
        let mut cache = ImageCache::open(root.clone());
        let image = cache.generate_hash(b"elsewhere");
        let target = dir.join(&image);
        fs::write(&target, b"keep").unwrap();
        let link = root.join(&image);
        symlink(&target, &link).unwrap();
        symlink(&target, root.join("cache.json")).unwrap();
        assert_eq!(cache.clear_images().unwrap(), 0);
        assert!(link.is_symlink());
        assert!(cache.save(true).is_err());
        assert!(cache.write_file(&link, b"changed").is_err());
        fs::remove_file(root.join("cache.json")).unwrap();
        fs::remove_file(link).unwrap();
        fs::remove_dir(&root).unwrap();
        symlink(&dir, &root).unwrap();
        assert!(cache.clear_images().is_err());
        assert_eq!(fs::read(&target).unwrap(), b"keep");
        fs::remove_file(root).unwrap();
        fs::remove_file(target).unwrap();
        fs::remove_dir(dir).unwrap();
    }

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
        let mut cache = ImageCache::open(dir.clone());
        let expires = cache.hashes.lock()[&url].expires;
        assert_eq!(cache.fetch_path(&url).await, Some(path.clone()));
        assert_eq!(cache.hashes.lock()[&url].expires, expires);
        assert!(!*cache.altered.get_mut());

        let old = expires - chrono::Duration::hours(1);
        cache.hashes.lock().get_mut(&url).unwrap().expires = old;
        assert_eq!(cache.fetch_path(&url).await, Some(path.clone()));
        assert!(*cache.altered.get_mut());
        cache.save(false).unwrap();
        assert!(ImageCache::open(dir.clone()).hashes.lock()[&url].expires > old);
        for name in ["redirect", "oversized"] {
            assert!(cache
                .fetch_path(&format!("{}/{name}", server.uri()))
                .await
                .is_none());
        }
        let unrelated = dir.join("unrelated.png");
        fs::write(&unrelated, b"other").unwrap();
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
