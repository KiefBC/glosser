pub mod deadlines;

use std::{sync::Arc, time::Duration};

use chrono::{DateTime, Utc};
use tokio::{runtime::Builder, sync::Mutex, time::timeout};
use twitch_miner::{
    core::{
        inventory::{DropsCampaign, TimedDrop},
        twitch::{AuthState, Claim, TwitchClient},
    },
    settings::Settings,
    utils::{create_nonce, CHARS_HEX_LOWER},
};

pub const INVENTORY_URL: &str = "https://www.twitch.tv/drops/inventory";

#[derive(Clone, Debug)]
pub struct Dashboard {
    pub campaigns: Vec<Campaign>,
    pub history: Arc<[Claim]>,
    pub updated_at: String,
}

#[derive(Clone, Debug)]
pub struct Campaign {
    pub id: String,
    pub name: String,
    pub game: String,
    pub cover: Option<String>,
    pub status: String,
    pub linked: bool,
    pub link_url: String,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub drops: Vec<Reward>,
}

#[derive(Clone, Debug)]
#[cfg_attr(test, derive(Default))]
pub struct Reward {
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub prerequisites: Vec<String>,
    pub id: String,
    pub name: String,
    pub images: Vec<String>,
    pub minutes: i32,
    pub estimated: bool,
    pub required: i32,
    pub claimed: bool,
    pub claimable: bool,
}

pub fn load_inventory() -> Result<Dashboard, &'static str> {
    let runtime = Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| "Could not start the inventory loader.")?;
    let result = runtime.block_on(async {
        let mut client = TwitchClient::new(crate::account::cookies_path()?, Settings::load());
        authenticate(&mut client).await?;
        client.gql_limiter.spawn_reset_task();
        let twitch = Arc::new(Mutex::new(client));
        refresh(&twitch, Duration::from_secs(30)).await
    });
    runtime.shutdown_timeout(Duration::from_secs(1));
    result
}

pub(crate) async fn authenticate(client: &mut TwitchClient) -> Result<(), &'static str> {
    let mut auth = AuthState::new();
    let token = auth
        .get_auth_token_from_cookie(&client.cookies_path)
        .filter(|token| !token.trim().is_empty())
        .ok_or("Sign in to Twitch to load your inventory.")?;
    let user_id = timeout(Duration::from_secs(10), auth.validate_token(client, &token))
        .await
        .map_err(|_| "Twitch sign-in verification timed out. Try again.")?
        .map_err(|_| "Could not verify your Twitch sign-in. Try again.")?
        .ok_or("Session unverified. Sign out and sign back in, or check TWITCH_AUTH_TOKEN.")?;
    auth.user_id = Some(user_id);
    auth.access_token = Some(token);
    auth.device_id = Some(create_nonce(CHARS_HEX_LOWER, 32));
    client.publish_auth(auth);
    client.load_claim_history(user_id);
    Ok(())
}

async fn refresh(
    twitch: &Arc<Mutex<TwitchClient>>,
    limit: Duration,
) -> Result<Dashboard, &'static str> {
    twitch.lock().await.set_self_arc(Arc::clone(twitch)).await;
    let result = timeout(limit, TwitchClient::refresh_inventory(twitch)).await;
    let (dashboard, maintenance) = {
        let mut client = twitch.lock().await;
        client.self_arc.write().await.take();
        let dashboard = Dashboard::from_client(&client, Utc::now());
        client.clear_inventory();
        (dashboard, client.mnt_task.take())
    };
    if let Some(task) = maintenance {
        task.abort();
        let _ = task.await;
    }
    result
        .map_err(|_| "Loading Twitch inventory timed out. Try again.")?
        .map_err(|_| "Could not load your Twitch inventory. Try again.")?;
    Ok(dashboard)
}

impl Dashboard {
    pub(crate) fn from_client(client: &TwitchClient, now: DateTime<Utc>) -> Self {
        let schedule = |campaign: &DropsCampaign| {
            if !campaign.valid || now >= campaign.ends_at {
                (2, campaign.ends_at, "Expired")
            } else if now < campaign.starts_at {
                (1, campaign.starts_at, "Upcoming")
            } else {
                (0, campaign.ends_at, "Active")
            }
        };
        let mut inventory: Vec<_> = client.campaign_catalog().collect();
        inventory
            .sort_unstable_by(|a, b| schedule(a).cmp(&schedule(b)).then_with(|| a.id.cmp(&b.id)));
        let campaigns = inventory
            .into_iter()
            .map(|campaign| {
                let (_, _, status) = schedule(campaign);
                let mut drops: Vec<_> = campaign
                    .timed_drops
                    .values()
                    .map(|drop| Reward::from_drop(drop, campaign.ends_at))
                    .collect();
                order_drops(&mut drops);
                Campaign {
                    id: campaign.id.clone(),
                    name: campaign.name.clone(),
                    game: campaign.game.name.clone(),
                    cover: artwork_url(&campaign.image_url),
                    status: status.to_owned(),
                    linked: campaign.linked,
                    link_url: campaign.link_url.clone(),
                    starts_at: campaign.starts_at,
                    ends_at: campaign.ends_at,
                    drops,
                }
            })
            .collect();
        Self {
            campaigns,
            history: client.claim_history(),
            updated_at: now.format("%H:%M:%S UTC").to_string(),
        }
    }
}

fn order_drops(drops: &mut [Reward]) {
    drops.sort_unstable_by(|a, b| a.required.cmp(&b.required).then_with(|| a.id.cmp(&b.id)));
    // Keep the shortest available reward first, but show its prerequisites above it.
    for index in 0..drops.len() {
        let pending = &mut drops[index..];
        let Some(next) = pending.iter().position(|drop| {
            !drop
                .prerequisites
                .iter()
                .any(|id| pending.iter().any(|r| r.id == *id))
        }) else {
            // Preserve the deterministic order of any cyclic dependencies.
            break;
        };
        pending[..=next].rotate_right(1);
    }
}

fn artwork_url(value: &str) -> Option<String> {
    let value = value.replace("{width}", "216").replace("{height}", "288");
    let url = url::Url::parse(&value).ok()?;
    let host = url.host_str()?;
    (url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && [".jtvnw.net", ".twitchcdn.net", ".ttvnw.net", ".twitch.tv"]
            .iter()
            .any(|suffix| host.ends_with(suffix)))
    .then(|| url.into())
}

impl Campaign {
    pub fn has_pending_drops(&self) -> bool {
        self.drops
            .iter()
            .any(|r| !r.claimed && (r.required > 0 || r.claimable))
    }

    pub fn account_link(&self) -> Option<url::Url> {
        if self.linked {
            return None;
        }
        url::Url::parse(&self.link_url)
            .ok()
            .filter(|url| {
                url.scheme() == "https"
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.port().is_none()
                    && url.domain().is_some_and(|domain| {
                        domain.contains('.')
                            && !domain.split('.').any(str::is_empty)
                            && !domain.ends_with(".localhost")
                            && !domain.ends_with(".local")
                    })
            })
            .or_else(|| url::Url::parse(INVENTORY_URL).ok())
    }
}

impl Reward {
    pub fn watch_time(&self) -> String {
        let prefix = if self.estimated { "~" } else { "" };
        format!(
            "{prefix}{} / {} min",
            self.minutes.clamp(0, self.required.max(0)),
            self.required
        )
    }

    pub(crate) fn from_drop(drop: &TimedDrop, ends_at: DateTime<Utc>) -> Self {
        let minutes = drop.current_minutes();
        let claimable = drop.base.can_claim(ends_at);
        let name = if drop.base.name.trim().is_empty() {
            drop.base.rewards_text(", ")
        } else {
            drop.base.name.clone()
        };
        Self {
            id: drop.base.id.clone(),
            starts_at: drop.base.starts_at,
            ends_at: drop.base.ends_at,
            prerequisites: drop.base.precondition_drops.clone(),
            name,
            images: drop
                .base
                .benefits
                .iter()
                .filter_map(|item| artwork_url(&item.image_url))
                .collect(),
            minutes,
            estimated: drop.extra_current_minutes > 0,
            required: drop.required_minutes,
            claimed: drop.base.is_claimed,
            claimable,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use wiremock::{matchers::method, Mock, MockServer, Request, ResponseTemplate};

    #[test]
    fn shorter_dependent_drops_follow_their_prerequisites() {
        let reward = |id: &str, required, prerequisite: Option<&str>| Reward {
            id: id.into(),
            required,
            prerequisites: prerequisite.into_iter().map(str::to_owned).collect(),
            ..Default::default()
        };
        let mut drops = [
            reward("last", 5, Some("second")),
            reward("independent", 10, None),
            reward("second", 15, Some("first")),
            reward("first", 30, None),
        ];
        order_drops(&mut drops);
        assert_eq!(
            drops.each_ref().map(|r| r.id.as_str()),
            ["independent", "first", "second", "last"]
        );
    }

    #[test]
    fn artwork_only_uses_twitch_https_hosts() {
        for value in [
            "file:///tmp/test",
            "http://static-cdn.jtvnw.net/a",
            "https://badjtvnw.net/a",
            "https://static-cdn.jtvnw.net.evil.com/",
            "https://user@static-cdn.jtvnw.net/",
        ] {
            assert!(artwork_url(value).is_none());
        }
    }

    fn client(server: &MockServer) -> Arc<Mutex<TwitchClient>> {
        let mut client = TwitchClient::new("".into(), Settings::load());
        client.gql_endpoint = server.uri();
        client.auth_state.write().user_id = Some(42);
        client.auth_state.write().access_token = Some("fixture-only".into());
        Arc::new(Mutex::new(client))
    }

    #[tokio::test]
    async fn loads_ordered_snapshot_and_releases_client() {
        let server = MockServer::start().await;
        let now = Utc::now();
        let start = now - chrono::Duration::hours(1);
        let end = now + chrono::Duration::hours(1);
        let campaign = |id: &str, start: DateTime<Utc>, end: DateTime<Utc>| {
            json!({
                "id": id, "name": "Winter", "startAt": start, "endAt": end, "status": "ACTIVE",
                "game": {"id": "12", "displayName": "Example", "boxArtURL": "https://static-cdn.jtvnw.net/game-{width}x{height}.jpg"},
                "self": {"isAccountConnected": true}, "allow": {"channels": null},
                "timeBasedDrops": []
            })
        };
        let reward = |id: &str, required: i32, progress: Value| {
            json!({
                "id": id, "startAt": start, "endAt": end, "requiredMinutesWatched": required,
                "benefitEdges": [{"benefit": {"id": id, "name": "Hat", "imageAssetURL":"https://static-cdn.jtvnw.net/hat.png"}}], "self": progress
            })
        };
        let mut active = campaign("live", start, end);
        active["timeBasedDrops"] = json!([
            reward(
                "ready",
                60,
                json!({"dropInstanceID": "reward-id", "currentMinutesWatched": 60})
            ),
            reward(
                "done",
                15,
                json!({"isClaimed": true, "dropInstanceID": "claimed-id"})
            ),
            reward("watching", 30, json!({"currentMinutesWatched": 7}))
        ]);
        active["timeBasedDrops"][2]["preconditionDrops"] = json!([{"id":"done"}]);
        let mut soon = campaign("soon", end, end + chrono::Duration::hours(2));
        soon["self"]["isAccountConnected"] = json!(false);
        soon["accountLinkURL"] =
            json!("https://accounts.example.com/connect?provider=twitch&game=12#drops");
        active["accountLinkURL"] = soon["accountLinkURL"].clone();
        let data = json!({
            "gameEventDrops": [
                {"id":"old", "name":"Boots", "game":{"displayName":"Past game"}, "lastAwardedAt":start},
                {"id":"done", "name":"Hat", "game":null, "lastAwardedAt":now}
            ],
            "dropCampaignsInProgress": [
                campaign("past", start - chrono::Duration::hours(2), start),
                soon,
                active
            ]
        });
        Mock::given(method("POST"))
            .respond_with(move |request: &Request| {
                let body = request.body_json::<Value>().unwrap();
                let user = match body[0]["operationName"].as_str() {
                    Some("Inventory") => json!({"inventory": data}),
                    Some("ViewerDropsDashboard") => json!({"dropCampaigns": []}),
                    _ => return ResponseTemplate::new(400),
                };
                ResponseTemplate::new(200).set_body_json(json!([{"data": {"currentUser": user}}]))
            })
            .mount(&server)
            .await;
        let twitch = client(&server);
        let dashboard = refresh(&twitch, Duration::from_secs(5)).await.unwrap();
        assert_eq!(Arc::strong_count(&twitch), 1);
        assert_eq!(server.received_requests().await.unwrap().len(), 2);
        assert!(dashboard.updated_at.ends_with(" UTC"));
        assert_eq!(dashboard.history.len(), 2);
        let latest = &dashboard.history[0];
        assert_eq!(latest.game.as_deref(), Some("Example"));
        assert_eq!(latest.reward, "Hat");
        assert_eq!(latest.at, Some(now));
        assert_eq!(dashboard.history[1].game.as_deref(), Some("Past game"));
        assert_eq!(dashboard.history[1].reward, "Boots");
        assert_eq!(dashboard.history[1].at, Some(start));
        let campaigns = dashboard.campaigns;
        assert_eq!(
            campaigns
                .iter()
                .map(|c| c.status.as_str())
                .collect::<Vec<_>>(),
            ["Active", "Upcoming", "Expired"]
        );
        let live = &campaigns[0];
        assert_eq!(live.id, "live");
        assert_eq!(live.name, "Winter");
        assert_eq!(live.game, "Example");
        assert!(live.linked);
        assert!(live.account_link().is_none());
        assert_eq!(
            campaigns[1].account_link().unwrap().as_str(),
            "https://accounts.example.com/connect?provider=twitch&game=12#drops"
        );
        assert_eq!(
            live.cover.as_deref(),
            Some("https://static-cdn.jtvnw.net/game-216x288.jpg")
        );
        assert_eq!(
            live.drops[0].images,
            ["https://static-cdn.jtvnw.net/hat.png"]
        );
        assert_eq!(live.ends_at, end);
        assert_eq!(live.starts_at, start);
        assert_eq!(live.drops[1].ends_at, end);
        assert_eq!(live.drops[1].prerequisites, ["done"]);
        let drops = &live.drops;
        assert_eq!(drops.len(), 3);
        assert_eq!(drops[0].id, "done");
        assert_eq!(drops[0].name, "Hat");
        assert_eq!(drops[0].minutes, 15);
        assert!(drops[0].claimed && !drops[0].claimable);
        assert_eq!((drops[1].minutes, drops[1].required), (7, 30));
        assert!(!drops[1].claimed && !drops[1].claimable);
        assert!(!drops[2].claimed && drops[2].claimable);
    }

    #[tokio::test]
    async fn failed_refresh_releases_client_and_hides_response_details() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {"errors": [{"message": "fixture-only"}]}
            ])))
            .mount(&server)
            .await;
        let twitch = client(&server);
        let error = refresh(&twitch, Duration::from_secs(5)).await.unwrap_err();
        assert_eq!(error, "Could not load your Twitch inventory. Try again.");
        assert_eq!(Arc::strong_count(&twitch), 1);
    }

    #[tokio::test]
    async fn timeout_releases_client() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(2)))
            .mount(&server)
            .await;
        let twitch = client(&server);
        let error = refresh(&twitch, Duration::from_millis(50))
            .await
            .unwrap_err();
        assert!(error.contains("timed out"));
        assert_eq!(Arc::strong_count(&twitch), 1);
    }
}
