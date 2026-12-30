use chrono::{DateTime, SecondsFormat, Utc};
use parking_lot::Mutex;
use rand::{thread_rng, Rng};
use std::sync::Arc;
use tokio::sync::Notify;
use tokio::time::sleep;

/// Random ASCII alphanumeric characters
pub const CHARS_ASCII: &str = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";

/// Random hex lowercase characters
pub const CHARS_HEX_LOWER: &str = "0123456789abcdef";

/// Random hex uppercase characters
pub const CHARS_HEX_UPPER: &str = "0123456789ABCDEF";

/// Game ID constants
pub mod game {
    pub const SPECIAL_GAME_IDS: &[u64] = &[509663, 509672];
}

/// Parse ISO timestamp string to DateTime
pub fn timestamp(s: &str) -> Option<DateTime<Utc>> {
    // Try with milliseconds first
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Some(dt.with_timezone(&Utc));
    }
    
    // Try without milliseconds
    let formats = [
        "%Y-%m-%dT%H:%M:%S.%fZ",
        "%Y-%m-%dT%H:%M:%SZ",
    ];
    
    for fmt in &formats {
        if let Ok(dt) = DateTime::parse_from_str(s, fmt) {
            return Some(dt.with_timezone(&Utc));
        }
    }
    
    None
}

/// Get current UTC time in ISO format
pub fn isonow() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::AutoSi, true)
}

/// Create a random nonce string
pub fn create_nonce(chars: &str, length: usize) -> String {
    let mut rng = thread_rng();
    let chars_vec: Vec<char> = chars.chars().collect();
    (0..length)
        .map(|_| chars_vec[rng.gen_range(0..chars_vec.len())])
        .collect()
}

/// Deduplicate a vector while preserving order
pub fn deduplicate<T: std::hash::Hash + Eq + Clone>(items: Vec<T>) -> Vec<T> {
    use std::collections::HashSet;
    let mut seen = HashSet::new();
    items.into_iter().filter(|item| {
        let should_insert = !seen.contains(item);
        seen.insert(item.clone());
        should_insert
    }).collect()
}

/// Chunk a slice into smaller slices
pub fn chunk<T: Clone>(items: &[T], chunk_size: usize) -> Vec<Vec<T>> {
    items
        .chunks(chunk_size)
        .map(|chunk| chunk.to_vec())
        .collect()
}

/// Game equality and hashing use only the ID because the name and slug can
/// vary between the stream directory and campaign inventory.
#[derive(Debug, Clone)]
pub struct Game {
    pub id: u64,
    pub name: String,
    pub slug: Option<String>,
}

impl PartialEq for Game {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Eq for Game {}

impl std::hash::Hash for Game {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.id.hash(state);
    }
}

impl Game {
    pub fn new(id: u64, name: String) -> Self {
        Self {
            id,
            name,
            slug: None,
        }
    }

    pub fn from_json(data: &serde_json::Value) -> Option<Self> {
        let id = data.get("id").and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_str().and_then(|s| s.parse::<u64>().ok()))
        })?;
        let name = data
            .get("displayName")
            .and_then(|v| v.as_str())
            .or_else(|| data.get("name").and_then(|v| v.as_str()))?
            .to_string();
        
        let slug = data.get("slug").and_then(|v| v.as_str()).map(String::from);
        
        Some(Self { id, name, slug })
    }

    /// Convert game name to slug
    pub fn generate_slug(name: &str) -> String {
        let mut slug = name.to_lowercase();
        
        // Remove apostrophes
        slug = slug.replace('\'', "");
        
        // Replace non-alphanumeric with dashes
        let mut result = String::new();
        let mut last_was_dash = false;
        
        for c in slug.chars() {
            if c.is_alphanumeric() {
                result.push(c);
                last_was_dash = false;
            } else if !last_was_dash {
                result.push('-');
                last_was_dash = true;
            }
        }
        
        // Strip leading/trailing dashes
        result.trim_matches('-').to_string()
    }

    pub fn slug(&self) -> String {
        self.slug
            .clone()
            .unwrap_or_else(|| Self::generate_slug(&self.name))
    }

    pub fn is_special(&self) -> bool {
        game::SPECIAL_GAME_IDS.contains(&self.id)
    }
}

impl std::fmt::Display for Game {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.name)
    }
}

/// Exponential backoff with jitter
pub struct ExponentialBackoff {
    base: f64,
    variance_min: f64,
    variance_max: f64,
    shift: f64,
    maximum: f64,
    steps: u32,
}

impl ExponentialBackoff {
    pub fn new(base: f64, variance: f64, shift: f64, maximum: f64) -> Self {
        assert!(base > 1.0, "Base has to be greater than 1");
        
        Self {
            base,
            variance_min: 1.0 - variance,
            variance_max: 1.0 + variance,
            shift,
            maximum,
            steps: 0,
        }
    }

    pub fn next_delay(&mut self) -> f64 {
        let value = self.base.powi(self.steps as i32)
            * (self.variance_min + thread_rng().gen_range(0.0..=1.0) * (self.variance_max - self.variance_min))
            + self.shift;
        
        if value > self.maximum {
            return self.maximum;
        }
        
        self.steps += 1;
        value
    }

    pub fn reset(&mut self) {
        self.steps = 0;
    }

    pub fn exp(&self) -> u32 {
        self.steps.saturating_sub(1)
    }
}

/// Rate limiter with capacity and time window
pub struct RateLimiter {
    total: Arc<Mutex<usize>>,
    concurrent: Arc<Mutex<usize>>,
    window: u64,
    capacity: usize,
    notify: Arc<Notify>,
}

impl RateLimiter {
    pub fn new(capacity: usize, window: u64) -> Self {
        Self {
            total: Arc::new(Mutex::new(0)),
            concurrent: Arc::new(Mutex::new(0)),
            window,
            capacity,
            notify: Arc::new(Notify::new()),
        }
    }

    async fn can_proceed(&self) -> bool {
        let total = *self.total.lock();
        let concurrent = *self.concurrent.lock();
        std::cmp::max(total, concurrent) < self.capacity
    }

    pub async fn acquire(&self) -> RateLimiterGuard<'_> {
        loop {
            if self.can_proceed().await {
                let mut total = self.total.lock();
                let mut concurrent = self.concurrent.lock();
                
                *total += 1;
                *concurrent += 1;
                
                return RateLimiterGuard {
                    limiter: self,
                    _permit: (),
                };
            }
            
            self.notify.notified().await;
        }
    }

    fn release(&self) {
        let mut concurrent = self.concurrent.lock();
        *concurrent -= 1;
        
        if *concurrent < self.capacity {
            self.notify.notify_waiters();
        }
    }

    async fn reset(&self) {
        let mut total = self.total.lock();
        *total = 0;
        
        let concurrent = *self.concurrent.lock();
        if concurrent < self.capacity {
            self.notify.notify_waiters();
        }
    }

    pub fn spawn_reset_task(&self) {
        let limiter = self.clone_inner();
        tokio::spawn(async move {
            loop {
                sleep(std::time::Duration::from_secs(limiter.window)).await;
                limiter.reset().await;
            }
        });
    }

    fn clone_inner(&self) -> Self {
        Self {
            total: self.total.clone(),
            concurrent: self.concurrent.clone(),
            window: self.window,
            capacity: self.capacity,
            notify: self.notify.clone(),
        }
    }
}

/// Guard for rate limiter
pub struct RateLimiterGuard<'a> {
    limiter: &'a RateLimiter,
    _permit: (),
}

impl Drop for RateLimiterGuard<'_> {
    fn drop(&mut self) {
        self.limiter.release();
    }
}

/// Awaitable value - allows setting a value once and waiting for it
pub struct AwaitableValue<T> {
    value: Arc<Mutex<Option<T>>>,
    notify: Arc<Notify>,
}

impl<T> AwaitableValue<T> {
    pub fn new() -> Self {
        Self {
            value: Arc::new(Mutex::new(None)),
            notify: Arc::new(Notify::new()),
        }
    }

    pub fn has_value(&self) -> bool {
        self.value.lock().is_some()
    }
}

impl<T: Clone> AwaitableValue<T> {
    pub async fn wait(&self) {
        if !self.has_value() {
            self.notify.notified().await;
        }
    }

    pub fn get_with_default(&self, default: T) -> T {
        self.value.lock().clone().unwrap_or(default)
    }

    pub async fn get(&self) -> T {
        self.wait().await;
        self.value.lock().clone().unwrap()
    }

    pub fn set(&self, value: T) {
        *self.value.lock() = Some(value);
        self.notify.notify_waiters();
    }

    pub fn clear(&self) {
        *self.value.lock() = None;
    }
}

impl<T> Default for AwaitableValue<T> {
    fn default() -> Self {
        Self::new()
    }
}

/// Minified JSON serialization
pub fn json_minify<T: serde::Serialize>(data: &T) -> String {
    serde_json::to_string(data).unwrap_or_default()
}

/// Merge JSON with template (fills missing keys)
pub fn merge_json(obj: &mut serde_json::Value, template: &serde_json::Value) {
    if let (Some(obj_map), Some(template_map)) = (obj.as_object_mut(), template.as_object()) {
        // Remove unknown keys
        obj_map.retain(|k, _| template_map.contains_key(k));
        
        // Fix type mismatches and merge nested objects
        for (key, template_value) in template_map {
            match obj_map.get_mut(key) {
                Some(obj_value) => {
                    if std::mem::discriminant(obj_value) != std::mem::discriminant(template_value) {
                        *obj_value = template_value.clone();
                    } else if obj_value.is_object() && template_value.is_object() {
                        merge_json(obj_value, template_value);
                    }
                }
                None => {
                    obj_map.insert(key.clone(), template_value.clone());
                }
            }
        }
    }
}

/// First to complete from multiple futures
pub async fn first_to_complete<F, T>(futures: Vec<F>) -> T
where
    F: std::future::Future<Output = T> + Unpin,
{
    use futures::future::select_ok;
    
    // Wrap each future and pin it
    let wrapped: Vec<_> = futures
        .into_iter()
        .map(|f| Box::pin(async move { Ok::<T, ()>(f.await) }))
        .collect();
    
    match select_ok(wrapped).await {
        Ok((value, _)) => value,
        Err(_) => panic!("All futures failed"),
    }
}

/// Register before starting the miner so an interrupt can also cancel sign-in.
pub fn shutdown_signal() -> std::io::Result<impl std::future::Future<Output = bool>> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut interrupt = signal(SignalKind::interrupt())?;
        let mut terminate = signal(SignalKind::terminate())?;
        Ok(async move {
            tokio::select! {
                event = interrupt.recv() => event.is_some(),
                event = terminate.recv() => event.is_some(),
            }
        })
    }
    #[cfg(not(unix))]
    Ok(async { tokio::signal::ctrl_c().await.is_ok() })
}

pub(crate) fn write_private(path: &std::path::Path, contents: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let temp = path.with_file_name(format!(".glosser-{}.tmp", create_nonce(CHARS_HEX_LOWER, 32)));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temp)?;
    let result = (|| {
        file.write_all(contents)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(temp);
    }
    result
}
