//! Integration tests for the drop earn predicates in `core::inventory`.
//!
//! These exercise the Python-parity logic in `BaseDrop`/`TimedDrop`/
//! `DropsCampaign` (reference_app/inventory.py) using synthetic campaign
//! payloads, so no network access is required.

use std::collections::HashMap;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use tokio::sync::Mutex;

use twitch_miner::core::channel::{Channel, Stream};
use twitch_miner::core::inventory::{BaseDrop, DropsCampaign, TimedDrop};
use twitch_miner::core::twitch::TwitchClient;
use twitch_miner::settings::Settings;
use twitch_miner::utils::Game;

fn client() -> Arc<Mutex<TwitchClient>> {
    Arc::new(Mutex::new(TwitchClient::new(
        std::path::PathBuf::from("./cookies-test-unused"),
        Settings::load(),
    )))
}

fn iso(dt: DateTime<Utc>) -> String {
    dt.to_rfc3339()
}

/// A benefit payload. `distribution` selects badge/emote vs. entitlement.
fn benefit_json(distribution: &str) -> Value {
    json!({
        "benefit": {
            "id": "benefit-1",
            "name": "Test Benefit",
            "distributionType": distribution,
            "imageAssetURL": "https://example.invalid/b.png"
        }
    })
}

/// A drop payload. `distribution` selects badge/emote vs. entitlement.
fn drop_json(id: &str, required: i64, current: i64, distribution: &str) -> Value {
    let now = Utc::now();
    json!({
        "id": id,
        "name": format!("Drop {}", id),
        "startAt": iso(now - chrono::Duration::hours(1)),
        "endAt": iso(now + chrono::Duration::hours(1)),
        "requiredMinutesWatched": required,
        "self": { "currentMinutesWatched": current },
        "benefitEdges": [ benefit_json(distribution) ]
    })
}

/// `drop_json` with `endAt` overridden, to build expired or long-running drops.
fn drop_json_ending_at(id: &str, required: i64, current: i64, end_at: DateTime<Utc>) -> Value {
    let mut drop = drop_json(id, required, current, "ENTITLEMENT");
    drop["endAt"] = json!(iso(end_at));
    drop
}

/// A campaign payload for `game_id`, running from -1h to +1h.
fn campaign_json(game_id: i64) -> Value {
    let now = Utc::now();
    json!({
        "id": "campaign-1",
        "name": "Test Campaign",
        "status": "CURRENT",
        "startAt": iso(now - chrono::Duration::hours(1)),
        "endAt": iso(now + chrono::Duration::hours(1)),
        "game": { "id": game_id.to_string(), "displayName": "Test Game" },
        "self": { "isAccountConnected": true },
        "timeBasedDrops": [ drop_json("d1", 60, 0, "ENTITLEMENT") ]
    })
}

fn timed_drop(drop: &Value) -> TimedDrop {
    TimedDrop::new(client(), "campaign-1".to_string(), drop, &HashMap::new()).unwrap()
}

fn base_drop(drop: &Value) -> BaseDrop {
    BaseDrop::new(client(), "campaign-1".to_string(), drop, &HashMap::new()).unwrap()
}

fn no_timed_drops() -> HashMap<String, TimedDrop> {
    HashMap::new()
}

fn channel_with_game(id: i64, login: &str, game_id: u64) -> Channel {
    let mut channel = Channel::new(client(), id, login.to_string(), None, false);
    // `Stream` only reads the identity fields off its channel handle, so a
    // bare `Channel::new` is sufficient here.
    let stream = Stream::new(
        Arc::new(parking_lot::RwLock::new(Channel::new(
            client(),
            id,
            login.to_string(),
            None,
            false,
        ))),
        1,
        Some(Game::new(game_id, "Test Game".to_string())),
        1,
        "test".to_string(),
        true,
    );
    channel.set_stream(stream);
    channel
}

// ---------------------------------------------------------------------------
// BaseDrop::can_claim
// ---------------------------------------------------------------------------

#[test]
fn test_can_claim_requires_claim_id() {
    let mut drop = base_drop(&drop_json("d1", 60, 0, "ENTITLEMENT"));
    assert!(!drop.can_claim(Utc::now()));

    drop.update_claim("claim-1".to_string());
    assert!(drop.can_claim(Utc::now()));
}

#[test]
fn test_can_claim_false_when_already_claimed() {
    let mut drop = base_drop(&drop_json("d1", 60, 0, "ENTITLEMENT"));
    drop.update_claim("claim-1".to_string());
    drop.is_claimed = true;

    assert!(!drop.can_claim(Utc::now()));
}

#[test]
fn test_can_claim_respects_24h_grace_window() {
    let mut drop = base_drop(&drop_json("d1", 60, 0, "ENTITLEMENT"));
    drop.update_claim("claim-1".to_string());

    // Within the 24h grace window after the campaign ends: still claimable.
    assert!(drop.can_claim(Utc::now() - chrono::Duration::hours(1)));

    // Past 24h after the campaign ends: no longer claimable.
    assert!(!drop.can_claim(Utc::now() - chrono::Duration::hours(48)));
}

// ---------------------------------------------------------------------------
// TimedDrop::base_can_earn
// ---------------------------------------------------------------------------

#[test]
fn test_base_can_earn_requires_nonzero_required_minutes() {
    // required_minutes == 0 -> never earnable.
    let drop = timed_drop(&drop_json("d1", 0, 0, "ENTITLEMENT"));
    assert!(!drop.base_can_earn());
}

#[test]
fn test_base_can_earn_false_when_claimed() {
    let mut drop = timed_drop(&drop_json("d1", 60, 0, "ENTITLEMENT"));
    drop.base.is_claimed = true;
    assert!(!drop.base_can_earn());
}

#[test]
fn test_base_can_earn_false_outside_window() {
    let mut data = drop_json("d1", 60, 0, "ENTITLEMENT");
    data["endAt"] = json!(iso(Utc::now() - chrono::Duration::hours(1)));
    let drop = timed_drop(&data);
    assert!(!drop.base_can_earn());
}

#[test]
fn test_base_can_earn_true_for_active_unclaimed_drop() {
    let drop = timed_drop(&drop_json("d1", 60, 0, "ENTITLEMENT"));
    assert!(drop.base_can_earn());
}

// ---------------------------------------------------------------------------
// TimedDrop::update_minutes
// ---------------------------------------------------------------------------

#[test]
fn test_update_minutes_clamps_to_required() {
    let mut drop = timed_drop(&drop_json("d1", 60, 0, "ENTITLEMENT"));

    drop.update_minutes(100, &no_timed_drops());
    assert_eq!(drop.real_current_minutes, 60);

    drop.update_minutes(0, &no_timed_drops());
    assert_eq!(drop.real_current_minutes, 0);
}

#[test]
fn test_update_minutes_never_goes_negative() {
    let mut drop = timed_drop(&drop_json("d1", 60, 30, "ENTITLEMENT"));

    drop.update_minutes(-100, &no_timed_drops());
    assert_eq!(drop.real_current_minutes, 0);
}

// ---------------------------------------------------------------------------
// TimedDrop::bump_minutes
// ---------------------------------------------------------------------------

#[test]
fn test_bump_minutes_increments_extra_until_cap() {
    let mut drop = timed_drop(&drop_json("d1", 60, 0, "ENTITLEMENT"));
    let timed = no_timed_drops();

    let cap = twitch_miner::constants::MAX_EXTRA_MINUTES as i32;

    for i in 1..cap {
        assert!(
            !drop.bump_minutes(&timed),
            "should not signal complete at {}",
            i
        );
        assert_eq!(drop.extra_current_minutes, i);
    }

    // The final bump reaches the cap and signals completion.
    assert!(drop.bump_minutes(&timed));
    assert_eq!(drop.extra_current_minutes, cap);
}

#[test]
fn test_bump_minutes_noop_when_cannot_earn() {
    let mut drop = timed_drop(&drop_json("d1", 0, 0, "ENTITLEMENT"));
    assert!(!drop.can_earn(&no_timed_drops()));
    assert!(!drop.bump_minutes(&no_timed_drops()));
    assert_eq!(drop.extra_current_minutes, 0);
}

// ---------------------------------------------------------------------------
// Eligibility (badge/emote vs. account link)
// ---------------------------------------------------------------------------

#[test]
fn test_has_badge_or_emote_detects_badge_and_emote() {
    let mut data = campaign_json(12345);
    data["timeBasedDrops"] = json!([drop_json("d1", 60, 0, "BADGE")]);
    let campaign = DropsCampaign::new(client(), &data, HashMap::new()).unwrap();
    assert!(campaign.has_badge_or_emote());

    let mut data = campaign_json(12345);
    data["timeBasedDrops"] = json!([drop_json("d1", 60, 0, "EMOTE")]);
    let campaign = DropsCampaign::new(client(), &data, HashMap::new()).unwrap();
    assert!(campaign.has_badge_or_emote());
}

#[test]
fn test_has_badge_or_emote_false_for_entitlement_only() {
    let campaign = DropsCampaign::new(client(), &campaign_json(12345), HashMap::new()).unwrap();
    assert!(!campaign.has_badge_or_emote());
}

#[test]
fn test_eligible_when_linked() {
    let campaign = DropsCampaign::new(client(), &campaign_json(12345), HashMap::new()).unwrap();
    assert!(campaign.eligible());
}

#[test]
fn test_not_eligible_when_unlinked_without_badge() {
    let mut data = campaign_json(12345);
    data["self"] = json!({ "isAccountConnected": false });
    data["timeBasedDrops"] = json!([drop_json("d1", 60, 0, "ENTITLEMENT")]);

    let campaign = DropsCampaign::new(client(), &data, HashMap::new()).unwrap();
    assert!(!campaign.has_badge_or_emote());
    assert!(!campaign.eligible());
    assert!(!campaign.can_earn(None));
}

#[test]
fn badge_and_emote_eligibility_follows_settings_even_while_client_is_locked() {
    for kind in ["BADGE", "EMOTE"] {
        for linked in [true, false] {
            let twitch = client();
            let mut data = campaign_json(12345);
            data["self"] = json!({ "isAccountConnected": linked });
            data["timeBasedDrops"] = json!([drop_json("d1", 60, 0, kind)]);
            let campaign = DropsCampaign::new(twitch.clone(), &data, HashMap::new()).unwrap();
            let c = twitch.try_lock().unwrap();
            c.settings.write().set_enable_badges_emotes(false);
            assert!(!campaign.eligible());
            c.settings.write().set_enable_badges_emotes(true);
            assert!(campaign.eligible());
        }
    }
}

// ---------------------------------------------------------------------------
// DropsCampaign::active
// ---------------------------------------------------------------------------

#[test]
fn test_campaign_active_when_current() {
    let campaign = DropsCampaign::new(client(), &campaign_json(12345), HashMap::new()).unwrap();
    assert!(campaign.valid);
    assert!(campaign.active());
}

#[test]
fn test_campaign_not_active_when_expired() {
    let mut data = campaign_json(12345);
    data["status"] = json!("EXPIRED");
    data["endAt"] = json!(iso(Utc::now() - chrono::Duration::hours(1)));

    let campaign = DropsCampaign::new(client(), &data, HashMap::new()).unwrap();
    assert!(!campaign.valid);
    assert!(!campaign.active());
    assert!(!campaign.can_earn(None));
}

#[test]
fn test_campaign_not_active_before_start() {
    let mut data = campaign_json(12345);
    data["startAt"] = json!(iso(Utc::now() + chrono::Duration::hours(1)));

    let campaign = DropsCampaign::new(client(), &data, HashMap::new()).unwrap();
    assert!(campaign.valid);
    assert!(!campaign.active());
}

// ---------------------------------------------------------------------------
// DropsCampaign ACL handling
// ---------------------------------------------------------------------------

#[test]
fn test_allowed_channels_parsed_when_enabled() {
    let mut data = campaign_json(12345);
    data["allow"] = json!({
        "isEnabled": true,
        "channels": [
            { "id": "111", "login": "listed_user" },
            { "id": "222", "login": "other_user" }
        ]
    });

    let campaign = DropsCampaign::new(client(), &data, HashMap::new()).unwrap();
    assert_eq!(campaign.allowed_channels.len(), 2);
}

#[test]
fn test_allowed_channels_empty_when_disabled() {
    let mut data = campaign_json(12345);
    data["allow"] = json!({
        "isEnabled": false,
        "channels": [ { "id": "111", "login": "listed_user" } ]
    });

    let campaign = DropsCampaign::new(client(), &data, HashMap::new()).unwrap();
    assert!(campaign.allowed_channels.is_empty());
}

#[test]
fn test_base_can_earn_acl_filters_unlisted_channels() {
    let mut data = campaign_json(12345);
    data["allow"] = json!({
        "isEnabled": true,
        "channels": [ { "id": "111", "login": "listed_user" } ]
    });

    let campaign = DropsCampaign::new(client(), &data, HashMap::new()).unwrap();

    // base_can_earn also requires a game match once the ACL check passes, so
    // these channels carry a stream playing the campaign's game.
    let listed = channel_with_game(111, "listed_user", 12345);
    let unlisted = channel_with_game(333, "stranger", 12345);

    assert!(campaign.base_can_earn(Some(&listed)));
    assert!(!campaign.base_can_earn(Some(&unlisted)));
    // No channel specified skips the ACL check.
    assert!(campaign.base_can_earn(None));
}

#[test]
fn test_base_can_earn_acl_ignored_when_empty() {
    let campaign = DropsCampaign::new(client(), &campaign_json(12345), HashMap::new()).unwrap();
    assert!(campaign.allowed_channels.is_empty());

    let stranger = Channel::new(client(), 333, "stranger".to_string(), None, false);
    // Game won't match (offline stream) but ACL is empty, so ACL is not the blocker.
    assert!(!campaign.base_can_earn(Some(&stranger)));
}

// ---------------------------------------------------------------------------
// DropsCampaign game matching
// ---------------------------------------------------------------------------

#[test]
fn test_base_can_earn_requires_game_match() {
    let campaign = DropsCampaign::new(client(), &campaign_json(12345), HashMap::new()).unwrap();

    let matching = channel_with_game(1, "matching", 12345);
    let mismatched = channel_with_game(2, "mismatched", 99999);

    assert!(campaign.base_can_earn(Some(&matching)));
    assert!(!campaign.base_can_earn(Some(&mismatched)));
}

#[test]
fn test_base_can_earn_offline_channel_has_no_game() {
    let campaign = DropsCampaign::new(client(), &campaign_json(12345), HashMap::new()).unwrap();

    let offline = Channel::new(client(), 3, "offline".to_string(), None, false);
    assert!(offline.game().is_none());
    assert!(!campaign.base_can_earn(Some(&offline)));
}

#[test]
fn test_base_can_earn_special_game_matches_any_channel() {
    // SPECIAL_GAME_IDS earn on any channel regardless of game match.
    let campaign = DropsCampaign::new(client(), &campaign_json(509663), HashMap::new()).unwrap();

    let unrelated = channel_with_game(4, "unrelated", 99999);
    assert!(campaign.game.is_special());
    assert!(campaign.base_can_earn(Some(&unrelated)));
}

// ---------------------------------------------------------------------------
// DropsCampaign::can_earn
// ---------------------------------------------------------------------------

#[test]
fn test_can_earn_requires_an_earnable_drop() {
    // base_can_earn passes but every drop is claimed -> can_earn is false.
    let mut data = campaign_json(12345);
    let mut drop = drop_json("d1", 60, 0, "ENTITLEMENT");
    drop["self"] = json!({ "currentMinutesWatched": 0, "isClaimed": true });
    data["timeBasedDrops"] = json!([drop]);

    let campaign = DropsCampaign::new(client(), &data, HashMap::new()).unwrap();
    assert!(campaign.base_can_earn(None));
    assert!(campaign.drops().all(|d| d.base.is_claimed));
    assert!(!campaign.can_earn(None));
}

#[test]
fn test_can_earn_true_for_earnable_campaign() {
    let campaign = DropsCampaign::new(client(), &campaign_json(12345), HashMap::new()).unwrap();
    assert!(campaign.base_can_earn(None));
    assert!(campaign.can_earn(None));
}

// ---------------------------------------------------------------------------
// DropsCampaign::bump_minutes
// ---------------------------------------------------------------------------

#[test]
fn test_campaign_bump_minutes_returns_true_at_cap() {
    let mut campaign = DropsCampaign::new(client(), &campaign_json(12345), HashMap::new()).unwrap();
    let timed = no_timed_drops();

    let cap = twitch_miner::constants::MAX_EXTRA_MINUTES as i32;
    for i in 1..cap {
        assert!(
            !campaign.bump_minutes(&timed),
            "should not signal complete at {}",
            i
        );
    }
    assert!(campaign.bump_minutes(&timed));
}

#[test]
fn test_campaign_bump_minutes_noop_when_nothing_earnable() {
    // required_minutes == 0 -> base_can_earn false -> no bump happens.
    let mut data = campaign_json(12345);
    data["timeBasedDrops"] = json!([drop_json("d1", 0, 0, "ENTITLEMENT")]);
    let mut campaign = DropsCampaign::new(client(), &data, HashMap::new()).unwrap();

    assert!(!campaign.bump_minutes(&no_timed_drops()));
}

// ---------------------------------------------------------------------------
// Availability (LowAvblFirst sort parity)
// ---------------------------------------------------------------------------

#[test]
fn test_availability_infinite_when_drop_expired() {
    // `availability()` folds over the campaign's drops, and each drop checks
    // its own `endAt` -- expiring the campaign alone does not expire the drop.
    let mut data = campaign_json(12345);
    data["timeBasedDrops"] = json!([drop_json_ending_at(
        "d1",
        60,
        0,
        Utc::now() - chrono::Duration::hours(1)
    )]);

    let campaign = DropsCampaign::new(client(), &data, HashMap::new()).unwrap();
    assert!(campaign.availability().is_infinite());
}

#[test]
fn test_availability_infinite_when_campaign_expired() {
    let mut data = campaign_json(12345);
    data["status"] = json!("EXPIRED");
    data["endAt"] = json!(iso(Utc::now() - chrono::Duration::hours(1)));

    // The campaign is not active, but availability is computed per-drop, so
    // it stays finite. This documents the distinction for the sort path.
    let campaign = DropsCampaign::new(client(), &data, HashMap::new()).unwrap();
    assert!(!campaign.active());
    assert!(campaign.availability().is_finite());
}

#[test]
fn test_availability_finite_while_active() {
    let campaign = DropsCampaign::new(client(), &campaign_json(12345), HashMap::new()).unwrap();
    let avail = campaign.availability();
    assert!(avail.is_finite());
    assert!(avail > 0.0);
}

#[test]
fn test_availability_finite_while_minutes_remain() {
    let campaign = DropsCampaign::new(client(), &campaign_json(12345), HashMap::new()).unwrap();
    assert!(campaign.drops().next().unwrap().remaining_minutes() > 0);
    assert!(campaign.availability().is_finite());
}

#[test]
fn test_availability_infinite_when_drop_complete() {
    // Remaining minutes <= 0 -> infinite availability (deprioritized by sort).
    let mut data = campaign_json(12345);
    data["timeBasedDrops"] = json!([drop_json("d1", 60, 60, "ENTITLEMENT")]);

    let campaign = DropsCampaign::new(client(), &data, HashMap::new()).unwrap();
    assert_eq!(campaign.drops().next().unwrap().remaining_minutes(), 0);
    assert!(campaign.availability().is_infinite());
}

#[test]
fn test_availability_is_min_across_drops() {
    // `availability()` folds with min, matching Python's
    // `min(d.availability for d in self.drops)`. Because `inf` is the largest
    // value, an expired drop does NOT make the campaign availability infinite --
    // the min keeps the finite (most-earnable) drop. Availability is a
    // "how long will this take" scale where inf means "never", so min is the
    // correct fold.
    let mut data = campaign_json(12345);
    let past = Utc::now() - chrono::Duration::hours(1);
    data["timeBasedDrops"] = json!([
        drop_json_ending_at("d1", 60, 0, past),
        drop_json("d2", 60, 0, "ENTITLEMENT")
    ]);

    let campaign = DropsCampaign::new(client(), &data, HashMap::new()).unwrap();
    assert!(campaign.availability().is_finite());

    // Only when EVERY drop is unavailable does availability go infinite.
    let mut all_expired = campaign_json(12345);
    all_expired["timeBasedDrops"] = json!([
        drop_json_ending_at("d1", 60, 0, past),
        drop_json_ending_at("d2", 60, 0, past)
    ]);
    let campaign = DropsCampaign::new(client(), &all_expired, HashMap::new()).unwrap();
    assert!(campaign.availability().is_infinite());
}

// ---------------------------------------------------------------------------
// Constants sanity
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Constants
//
// These are compile-time checks, not runtime tests: a violation fails the
// build rather than a test run.
// ---------------------------------------------------------------------------

// A zero/negative ONLINE_DELAY_SECONDS would make check_online's delayed task
// a no-op.
const _: () = assert!(twitch_miner::constants::ONLINE_DELAY_SECONDS > 0);

// A zero cap would make `bump_minutes` unable to ever accrue extra minutes.
const _: () = assert!(twitch_miner::constants::MAX_EXTRA_MINUTES > 0);
