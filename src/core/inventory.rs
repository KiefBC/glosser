use std::collections::HashMap;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use serde_json::Value;
use tokio::sync::Mutex;
use tracing::{error, info};

use crate::constants::MAX_EXTRA_MINUTES;
use crate::core::twitch::TwitchClient;
use crate::errors::Result;
use crate::utils::Game;

/// Remove dimensions from image URLs (e.g., -400x400.jpg)
pub fn remove_dimensions(url: &str) -> String {
    // Use regex-friendly pattern: match dimensions before extension, then strip
    let re = regex::Regex::new(r"-\d+x\d+\.(jpg|png|gif)$").unwrap();
    re.replace(url, |caps: &regex::Captures| {
        let ext = caps.get(1).unwrap().as_str();
        // Re-emit the dot plus extension (dimensions removed)
        format!(".{}", ext)
    }).to_string()
}

/// Benefit type enum
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BenefitType {
    Unknown,
    Badge,
    Emote,
    DirectEntitlement,
}

impl BenefitType {
    fn from_str(s: &str) -> Self {
        match s {
            "BADGE" => BenefitType::Badge,
            "EMOTE" => BenefitType::Emote,
            "DIRECT_ENTITLEMENT" => BenefitType::DirectEntitlement,
            _ => BenefitType::Unknown,
        }
    }

    pub fn is_badge_or_emote(&self) -> bool {
        matches!(self, BenefitType::Badge | BenefitType::Emote)
    }
}

/// Represents a benefit (badge, emote, or direct entitlement)
#[derive(Debug, Clone)]
pub struct Benefit {
    pub id: String,
    pub name: String,
    pub benefit_type: BenefitType,
    pub image_url: String,
}

impl Benefit {
    pub fn new(data: &Value) -> Result<Self> {
        let benefit_data = data.get("benefit").ok_or_else(|| anyhow::anyhow!("Missing 'benefit' field"))?;
        
        Ok(Self {
            id: benefit_data.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            name: benefit_data.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            benefit_type: BenefitType::from_str(
                benefit_data.get("distributionType").and_then(|v| v.as_str()).unwrap_or("")
            ),
            image_url: benefit_data.get("imageAssetURL").and_then(|v| v.as_str()).unwrap_or("").to_string(),
        })
    }
}

pub(super) enum ClaimResult {
    Awarded,
    AlreadyClaimed,
    Unconfirmed,
}

/// Base drop structure
#[derive(Clone)]
pub struct BaseDrop {
    pub twitch: Arc<Mutex<TwitchClient>>,
    pub id: String,
    pub name: String,
    pub campaign_id: String,
    pub benefits: Vec<Benefit>,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub claim_id: Option<String>,
    pub is_claimed: bool,
    pub precondition_drops: Vec<String>,
}

impl BaseDrop {
    pub fn new(
        twitch: Arc<Mutex<TwitchClient>>,
        campaign_id: String,
        data: &Value,
        claimed_benefits: &HashMap<String, DateTime<Utc>>,
    ) -> Result<Self> {
        let id = data.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let name = data.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
        
        let benefits: Vec<Benefit> = data
            .get("benefitEdges")
            .and_then(|v| v.as_array())
            .map(|arr| arr.iter().filter_map(|b| Benefit::new(b).ok()).collect())
            .unwrap_or_default();

        let starts_at = data
            .get("startAt")
            .and_then(|v| v.as_str())
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|dt| dt.with_timezone(&Utc))
            .unwrap_or_else(Utc::now);

        let ends_at = data
            .get("endAt")
            .and_then(|v| v.as_str())
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|dt| dt.with_timezone(&Utc))
            .unwrap_or_else(Utc::now);

        let mut claim_id = None;
        let mut is_claimed = false;

        if let Some(self_data) = data.get("self") {
            claim_id = self_data.get("dropInstanceID")
                .and_then(|v| v.as_str())
                .filter(|id| !id.is_empty())
                .map(str::to_owned);
            is_claimed = self_data.get("isClaimed").and_then(|v| v.as_bool()).unwrap_or(false);
        } else {
            // Check if benefits were claimed during the drop window
            let claimed_dts: Vec<DateTime<Utc>> = benefits
                .iter()
                .filter_map(|b| claimed_benefits.get(&b.id).copied())
                .collect();
            
            if !claimed_dts.is_empty() && claimed_dts.iter().all(|dt| *dt >= starts_at && *dt < ends_at) {
                is_claimed = true;
            }
        }

        let precondition_drops = data
            .get("preconditionDrops")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|d| d.get("id").and_then(|v| v.as_str()).map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();

        Ok(Self {
            twitch,
            id,
            name,
            campaign_id,
            benefits,
            starts_at,
            ends_at,
            claim_id,
            is_claimed,
            precondition_drops,
        })
    }

    pub fn preconditions_met(&self, timed_drops: &HashMap<String, TimedDrop>) -> bool {
        self.precondition_drops
            .iter()
            .all(|pid| timed_drops.get(pid).map(|d| d.base.is_claimed).unwrap_or(false))
    }

    fn needs_watch_time(&self) -> bool {
        !self.is_claimed && self.claim_id.is_none()
    }

    fn base_earn_conditions(&self, timed_drops: &HashMap<String, TimedDrop>) -> bool {
        self.needs_watch_time()
            && self.preconditions_met(timed_drops)
            && (!self.benefits.is_empty()
                || timed_drops.values().any(|drop| {
                    !drop.base.is_claimed && drop.base.precondition_drops.contains(&self.id)
                }))
    }

    fn base_can_earn(&self, timed_drops: &HashMap<String, TimedDrop>) -> bool {
        self.base_earn_conditions(timed_drops)
            && self.starts_at <= Utc::now()
            && Utc::now() < self.ends_at
    }

    pub fn can_earn(&self, timed_drops: &HashMap<String, TimedDrop>) -> bool {
        self.base_can_earn(timed_drops)
    }

    pub fn can_claim(&self, campaign_ends_at: DateTime<Utc>) -> bool {
        self.claim_id.is_some()
            && !self.is_claimed
            && Utc::now() < campaign_ends_at + chrono::Duration::hours(24)
    }

    pub fn update_claim(&mut self, claim_id: String) {
        self.claim_id = Some(claim_id);
    }

    pub async fn generate_claim(&mut self) -> Result<()> {
        let twitch = self.twitch.lock().await;
        let auth_state = twitch.auth_state.read();
        let user_id = auth_state.user_id.unwrap_or(0);
        
        self.claim_id = Some(format!("{}#{}#{}", user_id, self.campaign_id, self.id));
        Ok(())
    }

    pub fn rewards_text(&self, delim: &str) -> String {
        self.benefits
            .iter()
            .map(|b| b.name.as_str())
            .collect::<Vec<_>>()
            .join(delim)
    }

    pub async fn claim(&mut self, timed_drops: &HashMap<String, TimedDrop>, campaign_ends_at: DateTime<Utc>) -> Result<bool> {
        let result = self._claim(timed_drops, campaign_ends_at).await?;
        
        if result {
            self.is_claimed = true;
            info!("Claimed drop: {}", self.rewards_text(", "));
        } else {
            error!("Drop claim has potentially failed! Drop ID: {}", self.id);
        }
        
        Ok(result)
    }

    async fn _claim(&mut self, _timed_drops: &HashMap<String, TimedDrop>, _campaign_ends_at: DateTime<Utc>) -> Result<bool> {
        if self.is_claimed {
            return Ok(true);
        }
        
        if !self.can_claim(_campaign_ends_at) {
            return Ok(false);
        }

        let Some(claim_id) = &self.claim_id else {
            return Ok(false);
        };

        Ok(!matches!(Self::claim_instance(&self.twitch, claim_id).await?, ClaimResult::Unconfirmed))
    }

    pub(super) async fn claim_instance(twitch: &Arc<Mutex<TwitchClient>>, claim_id: &str) -> Result<ClaimResult> {
        let op = {
            let client = twitch.lock().await;
            crate::core::twitch::GQLOperation::from_persisted(&client.gql_queries["ClaimDrop"])
                .with_variables(serde_json::json!({"input": {"dropInstanceID": claim_id}}))
        };
        let response = TwitchClient::shared_gql_request(twitch, vec![op]).await?;

        let data = response.get("data").unwrap_or(&serde_json::Value::Null);
        
        if let Some(errors) = data.get("errors").and_then(|v| v.as_array()) {
            if !errors.is_empty() {
                return Ok(ClaimResult::Unconfirmed);
            }
        }

        if let Some(claim_data) = data.get("claimDropRewards") {
            if claim_data.is_null() {
                return Ok(ClaimResult::Unconfirmed);
            }
            
            if let Some(status) = claim_data.get("status").and_then(|v| v.as_str()) {
                return Ok(match status {
                    "ELIGIBLE_FOR_ALL" => ClaimResult::Awarded,
                    "DROP_INSTANCE_ALREADY_CLAIMED" => ClaimResult::AlreadyClaimed,
                    _ => ClaimResult::Unconfirmed,
                });
            }
        }

        Ok(ClaimResult::Unconfirmed)
    }
}

/// Timed drop with minute tracking
#[derive(Clone)]
pub struct TimedDrop {
    pub base: BaseDrop,
    pub real_current_minutes: i32,
    pub required_minutes: i32,
    pub extra_current_minutes: i32,
}

impl TimedDrop {
    pub fn new(
        twitch: Arc<Mutex<TwitchClient>>,
        campaign_id: String,
        data: &Value,
        claimed_benefits: &HashMap<String, DateTime<Utc>>,
    ) -> Result<Self> {
        let base = BaseDrop::new(
            Arc::clone(&twitch),
            campaign_id,
            data,
            claimed_benefits,
        )?;

        let real_current_minutes = data
            .get("self")
            .and_then(|s| s.get("currentMinutesWatched"))
            .and_then(|v| v.as_i64())
            .unwrap_or(0) as i32;

        let required_minutes = data
            .get("requiredMinutesWatched")
            .and_then(|v| v.as_i64())
            .unwrap_or(0) as i32;

        let extra_current_minutes = 0;
        // Twitch may report stale minutes for an earned reward, even before manual collection.
        let real_current_minutes = if base.needs_watch_time() {
            real_current_minutes
        } else {
            required_minutes
        };

        Ok(Self {
            base,
            real_current_minutes,
            required_minutes,
            extra_current_minutes,
        })
    }

    pub fn current_minutes(&self) -> i32 {
        self.real_current_minutes + self.extra_current_minutes
    }

    pub fn remaining_minutes(&self) -> i32 {
        self.required_minutes - self.current_minutes()
    }

    pub fn total_required_minutes(&self, timed_drops: &HashMap<String, TimedDrop>) -> i32 {
        self.required_minutes + self.precondition_drops_total_required_minutes(timed_drops)
    }

    fn precondition_drops_total_required_minutes(&self, timed_drops: &HashMap<String, TimedDrop>) -> i32 {
        self.base
            .precondition_drops
            .iter()
            .filter_map(|pid| timed_drops.get(pid))
            .map(|d| d.total_required_minutes(timed_drops))
            .max()
            .unwrap_or(0)
    }

    pub fn total_remaining_minutes(&self, timed_drops: &HashMap<String, TimedDrop>) -> i32 {
        self.remaining_minutes() + self.precondition_drops_total_remaining_minutes(timed_drops)
    }

    fn precondition_drops_total_remaining_minutes(&self, timed_drops: &HashMap<String, TimedDrop>) -> i32 {
        self.base
            .precondition_drops
            .iter()
            .filter_map(|pid| timed_drops.get(pid))
            .map(|d| d.total_remaining_minutes(timed_drops))
            .max()
            .unwrap_or(0)
    }

    pub fn progress(&self) -> f64 {
        if self.current_minutes() <= 0 || self.required_minutes <= 0 {
            0.0
        } else if self.current_minutes() >= self.required_minutes {
            1.0
        } else {
            self.current_minutes() as f64 / self.required_minutes as f64
        }
    }

    pub fn base_can_earn(&self) -> bool {
        self.base.needs_watch_time()
            && self.base.starts_at <= Utc::now()
            && Utc::now() < self.base.ends_at
            && self.required_minutes > 0
            && self.extra_current_minutes < crate::constants::MAX_EXTRA_MINUTES as i32
    }

    pub fn availability(&self, timed_drops: &HashMap<String, TimedDrop>) -> f64 {
        let now = Utc::now();
        if self.required_minutes > 0 
            && self.total_remaining_minutes(timed_drops) > 0 
            && now < self.base.ends_at 
        {
            let minutes_remaining = (self.base.ends_at - now).num_minutes() as f64;
            minutes_remaining / self.total_remaining_minutes(timed_drops) as f64
        } else {
            f64::INFINITY
        }
    }

    fn base_earn_conditions(&self, timed_drops: &HashMap<String, TimedDrop>) -> bool {
        self.base.base_earn_conditions(timed_drops)
            && self.required_minutes > 0
            && self.extra_current_minutes < MAX_EXTRA_MINUTES as i32
    }

    pub fn can_earn(&self, timed_drops: &HashMap<String, TimedDrop>) -> bool {
        self.base_earn_conditions(timed_drops)
            && self.base.starts_at <= Utc::now()
            && Utc::now() < self.base.ends_at
    }

    pub fn add_minutes(&mut self, minutes: i32) {
        self.extra_current_minutes += minutes;
    }

    pub fn reset_extra_minutes(&mut self) {
        self.extra_current_minutes = 0;
    }

    pub fn update_real_minutes(&mut self, delta: i32) {
        self.real_current_minutes = self.real_current_minutes
            .saturating_add(delta)
            .clamp(0, self.required_minutes.max(0));
        self.extra_current_minutes = 0;
    }

    pub fn bump_minutes(&mut self, timed_drops: &HashMap<String, TimedDrop>) -> bool {
        if self.can_earn(timed_drops) {
            self.extra_current_minutes += 1;
            if self.extra_current_minutes >= MAX_EXTRA_MINUTES as i32 {
                return true;
            }
        }
        false
    }

    pub fn update_minutes(&mut self, new_minutes: i32, _timed_drops: &HashMap<String, TimedDrop>) {
        let mut delta = new_minutes - self.real_current_minutes;
        if self.real_current_minutes + delta < 0 {
            delta = -self.real_current_minutes;
        } else if self.real_current_minutes + delta > self.required_minutes {
            delta = self.required_minutes - self.real_current_minutes;
        }
        self.update_real_minutes(delta);
    }
}

/// A campaign allowlist entry with the channel login and display name from Twitch.
#[derive(Debug, Clone)]
pub struct AclChannel {
    pub id: i64,
    pub login: String,
    pub display_name: Option<String>,
}

impl AclChannel {
    pub fn from_json(data: &Value) -> Option<Self> {
        let id = data
            .get("id")
            .and_then(|v| v.as_i64())
            .or_else(|| data.get("id").and_then(|v| v.as_str()).and_then(|s| s.parse::<i64>().ok()))?;
        let login = data.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let display_name = data
            .get("displayName")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        Some(Self { id, login, display_name })
    }

    pub fn name(&self) -> String {
        match &self.display_name {
            Some(dn) => format!("{}({})", dn, self.login),
            None => self.login.clone(),
        }
    }
}

/// Represents a drops campaign
#[derive(Clone)]
pub struct DropsCampaign {
    pub(crate) settings: Option<Arc<parking_lot::RwLock<crate::settings::Settings>>>,
    pub twitch: Arc<Mutex<TwitchClient>>,
    pub id: String,
    pub name: String,
    pub game: Game,
    pub linked: bool,
    pub link_url: String,
    pub image_url: String,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub valid: bool,
    pub allowed_channels: Vec<AclChannel>,
    pub timed_drops: HashMap<String, TimedDrop>,
    /// Account-wide history shared by all campaigns in this inventory snapshot.
    pub claimed_benefits: Arc<HashMap<String, DateTime<Utc>>>,
}

impl DropsCampaign {
    pub fn new(
        twitch: Arc<Mutex<TwitchClient>>,
        data: &Value,
        claimed_benefits: HashMap<String, DateTime<Utc>>,
    ) -> Result<Self> {
        Self::with_claimed_benefits(twitch, data, Arc::new(claimed_benefits))
    }

    pub(super) fn with_claimed_benefits(
        twitch: Arc<Mutex<TwitchClient>>,
        data: &Value,
        claimed_benefits: Arc<HashMap<String, DateTime<Utc>>>,
    ) -> Result<Self> {
        let id = data.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let name = data.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
        
        let game_data = data.get("game").ok_or_else(|| anyhow::anyhow!("Missing 'game' field"))?;
        let game = Game::from_json(game_data).ok_or_else(|| anyhow::anyhow!("Invalid game data"))?;

        let linked = data
            .get("self")
            .and_then(|v| v.get("isAccountConnected"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        let link_url = data
            .get("accountLinkURL")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        let image_url = data
            .get("game")
            .and_then(|v| v.get("boxArtURL"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        let starts_at = data
            .get("startAt")
            .and_then(|v| v.as_str())
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|dt| dt.with_timezone(&Utc))
            .unwrap_or_else(Utc::now);

        let ends_at = data
            .get("endAt")
            .and_then(|v| v.as_str())
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|dt| dt.with_timezone(&Utc))
            .unwrap_or_else(Utc::now);

        let valid = data
            .get("status")
            .and_then(|v| v.as_str())
            .map(|s| s != "EXPIRED")
            .unwrap_or(false);

        let allowed_channels = data
            .get("allow")
            .and_then(|v| v.get("channels"))
            .and_then(|v| v.as_array())
            .filter(|_| {
                data.get("allow")
                    .and_then(|v| v.get("isEnabled"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true)
            })
            .map(|arr| {
                arr.iter()
                    .filter_map(AclChannel::from_json)
                    .collect()
            })
            .unwrap_or_default();

        let timed_drops = data
            .get("timeBasedDrops")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|d| {
                        TimedDrop::new(
                            Arc::clone(&twitch),
                            id.clone(),
                            d,
                            &claimed_benefits,
                        )
                        .ok()
                        .map(|drop| (drop.base.id.clone(), drop))
                    })
                    .collect()
            })
            .unwrap_or_default();

        let settings = twitch.try_lock().ok().map(|client| client.settings.clone());
        Ok(Self {
            settings,
            twitch,
            id,
            name,
            game,
            linked,
            link_url,
            image_url,
            starts_at,
            ends_at,
            valid,
            allowed_channels,
            timed_drops,
            claimed_benefits,
        })
    }

    pub fn claimed_drops(&self) -> usize {
        self.timed_drops.values().filter(|d| d.base.is_claimed).count()
    }

    pub fn total_drops(&self) -> usize {
        self.timed_drops.len()
    }

    pub fn drops(&self) -> impl Iterator<Item = &TimedDrop> {
        self.timed_drops.values()
    }

    pub fn eligible(&self) -> bool {
        if self.has_badge_or_emote() {
            return self
                .settings
                .as_ref()
                .is_some_and(|s| s.read().enable_badges_emotes());
        }
        self.linked
    }

    pub fn has_badge_or_emote(&self) -> bool {
        self.drops().any(|drop| {
            drop.base
                .benefits
                .iter()
                .any(|b| b.benefit_type == BenefitType::Badge || b.benefit_type == BenefitType::Emote)
        })
    }

    pub fn active(&self) -> bool {
        self.valid && self.starts_at <= Utc::now() && Utc::now() < self.ends_at
    }

    pub fn finished(&self) -> bool {
        self.drops().all(|d| d.base.is_claimed || d.required_minutes <= 0)
    }

    /// Check campaign eligibility, optionally restricting it to a channel.
    pub fn base_can_earn(&self, channel: Option<&crate::core::channel::Channel>) -> bool {
        self.channel_matches(channel, false)
    }

    fn channel_matches(
        &self,
        channel: Option<&crate::core::channel::Channel>,
        ignore_channel_status: bool,
    ) -> bool {
        if !self.eligible() || !self.active() {
            return false;
        }
        let Some(channel) = channel else { return true };
        (self.allowed_channels.is_empty() || self.allowed_channels.iter().any(|c| c.id == channel.id))
            && (ignore_channel_status
                || self.game.is_special()
                || channel.game().is_some_and(|g| g == self.game))
    }

    pub fn can_earn(&self, channel: Option<&crate::core::channel::Channel>) -> bool {
        self.base_can_earn(channel) && self.drops().any(|d| d.can_earn(&self.timed_drops))
    }

    pub fn can_earn_channel(
        &self,
        channel: &crate::core::channel::Channel,
        ignore_channel_status: bool,
    ) -> bool {
        self.channel_matches(Some(channel), ignore_channel_status)
            && self.drops().any(|d| d.can_earn(&self.timed_drops))
    }

    pub fn can_earn_within(&self, stamp: DateTime<Utc>) -> bool {
        let now = Utc::now();
        self.eligible()
            && self.valid
            && self.ends_at > now
            && self.starts_at < stamp
            && self.drops().any(|d| {
                d.base.ends_at > now
                    && d.base.starts_at < stamp
                    && d.base_earn_conditions(&self.timed_drops)
            })
    }

    pub fn remaining_drops(&self) -> usize {
        self.drops().filter(|d| !d.base.is_claimed).count()
    }

    pub fn required_minutes(&self) -> i32 {
        self.drops()
            .map(|d| d.total_required_minutes(&self.timed_drops))
            .max()
            .unwrap_or(0)
    }

    pub fn remaining_minutes(&self) -> i32 {
        self.drops()
            .map(|d| d.total_remaining_minutes(&self.timed_drops))
            .max()
            .unwrap_or(0)
    }

    pub fn progress(&self) -> f64 {
        if self.total_drops() == 0 {
            return 0.0;
        }
        self.drops().map(|d| d.progress()).sum::<f64>() / self.total_drops() as f64
    }

    pub fn availability(&self) -> f64 {
        self.drops()
            .map(|d| d.availability(&self.timed_drops))
            .fold(f64::INFINITY, f64::min)
    }

    pub fn first_drop(&self) -> Option<&TimedDrop> {
        if !self.base_can_earn(None) {
            return None;
        }
        self.drops()
            .filter(|d| d.can_earn(&self.timed_drops))
            .min_by_key(|d| d.remaining_minutes())
    }

    pub fn get_drop(&self, drop_id: &str) -> Option<&TimedDrop> {
        self.timed_drops.get(drop_id)
    }

    pub fn bump_minutes(&mut self, timed_drops: &HashMap<String, TimedDrop>) -> bool {
        // NOTE: Use a temporary list to ensure all drops are bumped before checking
        let mut bumped_any = false;
        for drop in self.timed_drops.values_mut() {
            if drop.bump_minutes(timed_drops) {
                bumped_any = true;
            }
        }
        bumped_any
    }

    pub fn update_real_minutes(&mut self, delta: i32) {
        // A stream advances parallel drops, but never a locked step in a chain.
        let eligible: Vec<_> = self.timed_drops.iter()
            .filter(|(_, drop)| drop.base.can_earn(&self.timed_drops))
            .map(|(id, _)| id.clone())
            .collect();
        for id in eligible {
            if let Some(drop) = self.timed_drops.get_mut(&id) {
                drop.update_real_minutes(delta);
            }
        }
    }

    pub fn preconditions_chain(&self) -> Vec<String> {
        let mut chain = Vec::new();
        let mut visited = std::collections::HashSet::new();
        
        for drop in self.timed_drops.values() {
            self._collect_preconditions(&drop.base.id, &mut chain, &mut visited);
        }
        
        chain
    }

    fn _collect_preconditions(&self, drop_id: &str, chain: &mut Vec<String>, visited: &mut std::collections::HashSet<String>) {
        if visited.contains(drop_id) {
            return;
        }
        
        visited.insert(drop_id.to_string());
        
        if let Some(drop) = self.timed_drops.get(drop_id) {
            for precondition in &drop.base.precondition_drops {
                self._collect_preconditions(precondition, chain, visited);
            }
        }
        
        chain.push(drop_id.to_string());
    }
}
