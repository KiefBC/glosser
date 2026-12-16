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
    twitch: Arc<Mutex<TwitchClient>>,
    cache_path: PathBuf,
    hashes: Arc<Mutex<Hashes>>,
    altered: bool,
}

impl ImageCache {
    const LIFETIME_DAYS: i64 = 7;

    pub fn new(twitch: Arc<Mutex<TwitchClient>>) -> Self {
        let cache_path = Self::get_cache_path();
        
        // Create cache directory if it doesn't exist
        if let Err(e) = fs::create_dir_all(&cache_path) {
            warn!("Failed to create cache directory: {}", e);
        }

        let cache_db = cache_path.join("cache.json");
        let mut hashes = Self::load_cache_db(&cache_db);
        
        // Cleanup expired entries
        let altered = Self::cleanup_expired(&mut hashes, &cache_path);
        
        // Cleanup orphaned files if we had to reset the database
        if altered {
            Self::cleanup_orphaned_files(&cache_path, &hashes);
        }

        Self {
            twitch,
            cache_path,
            hashes: Arc::new(Mutex::new(hashes)),
            altered,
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
                Ok(content) => {
                    match serde_json::from_str(&content) {
                        Ok(hashes) => {
                            info!("Loaded image cache from {:?}", path);
                            hashes
                        }
                        Err(e) => {
                            debug!("Failed to parse cache database: {}, starting fresh", e);
                            HashMap::new()
                        }
                    }
                }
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

    fn cleanup_expired(hashes: &mut Hashes, cache_path: &Path) -> bool {
        let now = Utc::now();
        let mut altered = false;
        let mut hash_counts: HashMap<ImageHash, usize> = HashMap::new();

        // Count valid hashes and remove expired entries
        hashes.retain(|_, expiring_hash| {
            if now >= expiring_hash.expires {
                altered = true;
                false
            } else {
                *hash_counts.entry(expiring_hash.hash.clone()).or_insert(0) += 1;
                true
            }
        });

        // Delete files for hashes that are no longer referenced
        for (img_hash, count) in hash_counts {
            if count == 0 {
                let file_path = cache_path.join(&img_hash);
                if let Err(e) = fs::remove_file(file_path) {
                    debug!("Failed to remove orphaned cache file: {}", e);
                }
            }
        }

        altered
    }

    fn cleanup_orphaned_files(cache_path: &Path, hashes: &Hashes) {
        let valid_hashes: HashMap<ImageHash, ()> = hashes
            .values()
            .map(|eh| (eh.hash.clone(), ()))
            .collect();

        if let Ok(entries) = fs::read_dir(cache_path) {
            for entry in entries.flatten() {
                if let Some(filename) = entry.file_name().to_str() {
                    if filename.ends_with(".png") && !valid_hashes.contains_key(filename) {
                        let file_path = entry.path();
                        if let Err(e) = fs::remove_file(file_path) {
                            debug!("Failed to remove orphaned file: {}", e);
                        }
                    }
                }
            }
        }
    }

    pub fn save(&mut self, force: bool) -> Result<(), Box<dyn std::error::Error>> {
        if !self.altered && !force {
            return Ok(());
        }

        let cache_db = self.cache_path.join("cache.json");
        let hashes = self.hashes.lock();
        let content = serde_json::to_string_pretty(&*hashes)?;
        fs::write(&cache_db, content)?;

        self.altered = false;
        info!("Saved image cache to {:?}", cache_db);
        Ok(())
    }

    fn new_expires(&self) -> DateTime<Utc> {
        Utc::now() + chrono::Duration::days(Self::LIFETIME_DAYS)
    }

    pub async fn get(&self, url: &str) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        let cached_hash = {
            let mut hashes = self.hashes.lock();

            // Check if we have a cached version
            if let Some(expiring_hash) = hashes.get(url) {
                let img_hash = &expiring_hash.hash;
                let file_path = self.cache_path.join(img_hash);

                // Update expiration
                if let Some(eh) = hashes.get_mut(url) {
                    eh.expires = self.new_expires();
                }

                // Try to load from cache
                if let Ok(data) = fs::read(&file_path) {
                    return Ok(data);
                }
            }
            None::<String>
        };
        let _ = cached_hash;

        // Fetch from network
        let client = reqwest::Client::new();
        let response = client.get(url).send().await?;

        if response.status().is_success() {
            let data = response.bytes().await?.to_vec();
            
            // Generate hash and save to cache
            let img_hash = self.generate_hash(&data);
            let file_path = self.cache_path.join(&img_hash);
            
            if let Err(e) = fs::write(&file_path, &data) {
                warn!("Failed to write cache file: {}", e);
            }

            // Update database
            let mut hashes = self.hashes.lock();
            hashes.insert(
                url.to_string(),
                ExpiringHash {
                    hash: img_hash,
                    expires: self.new_expires(),
                },
            );

            Ok(data)
        } else {
            // Return empty image as fallback
            Ok(vec![])
        }
    }

    fn generate_hash(&self, data: &[u8]) -> ImageHash {
        use sha2::{Sha256, Digest};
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
                    if filename.ends_with(".png") {
                        let file_path = entry.path();
                        if let Err(e) = fs::remove_file(file_path) {
                            debug!("Failed to remove cache file: {}", e);
                        }
                    }
                }
            }
        }

        self.altered = true;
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