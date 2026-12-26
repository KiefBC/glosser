use super::*;
use crate::core::channel::{DropProgress, Stream};
use crate::core::inventory::DropsCampaign;
use crate::settings::Settings;
use serde_json::{json, Value};
use tokio::sync::Mutex;
use wiremock::{matchers::method, Mock, MockServer, ResponseTemplate};

type ClientRef = Arc<Mutex<TwitchClient>>;

pub(super) fn campaign_data() -> Value {
    let now = chrono::Utc::now();
    let start = now - chrono::Duration::hours(1);
    let end = now + chrono::Duration::hours(1);
    let drop = |id: &str, required| {
        json!({
            "id": id, "startAt": start, "endAt": end,
            "self": {"currentMinutesWatched": 0},
            "requiredMinutesWatched": required,
            "benefitEdges": [{"benefit":{"name":"chest","distributionType":"ENTITLEMENT"}}]
        })
    };
    json!({
        "allow":{"isEnabled":false,"channels":null},
        "id":"campaign", "status":"ACTIVE", "startAt":start, "endAt":end,
        "self":{"isAccountConnected":true}, "game":{"id":"42", "displayName":"game"},
        "timeBasedDrops":[drop("expected",15),drop("other",30)]
    })
}

pub(in crate::core) async fn watching(twitch: &ClientRef) -> Channel {
    let campaign = DropsCampaign::new(twitch.clone(), &campaign_data(), HashMap::new()).unwrap();
    let mut channel = Channel::new(twitch.clone(), 7, "stream".into(), None, false);
    channel.set_stream(Stream::new(
        Arc::new(RwLock::new(channel.clone())),
        1,
        Some(campaign.game.clone()),
        10,
        "live".into(),
        true,
    ));
    let mut client = twitch.lock().await;
    client
        .channels
        .insert(7, Arc::new(Mutex::new(channel.clone())));
    client.wanted_games.push(campaign.game.clone());
    client.drops = campaign.timed_drops.clone();
    client
        .campaigns
        .insert(campaign.id.clone(), campaign.clone());
    client.inventory.push(campaign);
    client.set_watching(7, None);
    channel
}

fn client() -> ClientRef {
    let mut settings = Settings::load();
    settings.set_auto_claim(true);
    Arc::new(Mutex::new(TwitchClient::new("unused".into(), settings)))
}

fn authenticate(c: &TwitchClient) {
    let mut auth = c.auth_state.write();
    auth.user_id = Some(42);
    auth.access_token = Some("test".into());
    auth.device_id = Some("test".into());
}

async fn progress(twitch: &ClientRef, id: &str, minutes: i32) {
    let message = json!({"type":"drop-progress","data":{
        "drop_id":id,"current_progress_min":minutes,"required_progress_min":15
    }});
    TwitchClient::process_drops(twitch, 42, &message)
        .await
        .unwrap();
}

fn assert_minutes(c: &TwitchClient, id: &str, real: i32, extra: i32) {
    for drop in [
        &c.inventory[0].timed_drops[id],
        &c.campaigns["campaign"].timed_drops[id],
        &c.drops[id],
    ] {
        assert_eq!(
            (drop.real_current_minutes, drop.extra_current_minutes),
            (real, extra),
            "{id}"
        );
    }
}

#[tokio::test]
async fn websocket_minutes_replace_estimates_and_update_all_lookups() {
    let twitch = client();
    let ch = watching(&twitch).await;
    twitch.lock().await.apply_watch_progress(&ch, None);
    progress(&twitch, "expected", 2).await;
    progress(&twitch, "expected", 3).await;
    let c = twitch.lock().await;
    assert_eq!(c.drop_progress.read()["expected"].current_minutes, 3);
    assert_minutes(&c, "expected", 3, 0);
    assert_minutes(&c, "other", 3, 0);
}

#[tokio::test]
async fn current_drop_updates_inventory_once_per_campaign_delta() {
    let twitch = client();
    let ch = watching(&twitch).await;
    let mut c = twitch.lock().await;
    for (id, minutes) in [("expected", 4), ("other", 4), ("other", 7)] {
        c.apply_watch_progress(
            &ch,
            Some(json!({"dropID":id,"currentMinutesWatched":minutes})),
        );
    }
    assert_minutes(&c, "expected", 7, 0);
    assert_minutes(&c, "other", 7, 0);
    assert_eq!(c.drop_progress.read()["expected"].current_minutes, 7);
}

#[tokio::test]
async fn unrelated_current_drop_cannot_credit_a_different_game() {
    let twitch = client();
    let ch = watching(&twitch).await;
    let mut c = twitch.lock().await;
    let mut foreign = campaign_data();
    foreign["id"] = json!("foreign");
    foreign["game"]["id"] = json!("99");
    foreign["timeBasedDrops"] = json!([foreign["timeBasedDrops"][0]]);
    foreign["timeBasedDrops"][0]["id"] = json!("unrelated");
    let foreign = DropsCampaign::new(twitch.clone(), &foreign, HashMap::new()).unwrap();
    c.drops.extend(foreign.timed_drops.clone());
    c.campaigns.insert(foreign.id.clone(), foreign.clone());
    c.inventory.push(foreign);
    c.apply_watch_progress(
        &ch,
        Some(json!({"dropID":"unrelated","currentMinutesWatched":2720})),
    );
    assert_eq!(c.drops["unrelated"].current_minutes(), 0);
    assert_minutes(&c, "expected", 0, 1);
    assert!(c.drop_progress.read().is_empty());
}

#[tokio::test]
async fn unknown_current_drop_keeps_estimates_separate_from_confirmed_progress() {
    let twitch = client();
    let ch = watching(&twitch).await;
    progress(&twitch, "expected", 2).await;
    let mut c = twitch.lock().await;
    c.apply_watch_progress(
        &ch,
        Some(json!({"dropID":"unknown","currentMinutesWatched":2721})),
    );
    assert_minutes(&c, "expected", 2, 1);
    assert_eq!(c.drop_progress.read()["expected"].current_minutes, 2);
}

#[tokio::test]
async fn unrelated_websocket_completion_does_not_stop_the_watcher() {
    let twitch = client();
    watching(&twitch).await;
    progress(&twitch, "unrelated", 15).await;
    let c = twitch.lock().await;
    assert_eq!(*c.watching_channel.read(), Some(7));
    assert!(c.drop_progress.read().is_empty());
}

#[tokio::test]
async fn blocked_drop_cannot_advance_an_earnable_sibling() {
    let twitch = client();
    watching(&twitch).await;
    {
        let mut c = twitch.lock().await;
        c.inventory[0]
            .timed_drops
            .get_mut("expected")
            .unwrap()
            .base
            .precondition_drops
            .push("other".into());
    }
    progress(&twitch, "expected", 4).await;
    let c = twitch.lock().await;
    assert_minutes(&c, "expected", 0, 0);
    assert!(c.drop_progress.read().is_empty());
}

#[tokio::test]
async fn correction_cannot_make_another_drop_negative() {
    let twitch = client();
    watching(&twitch).await;
    twitch.lock().await.inventory[0]
        .timed_drops
        .get_mut("expected")
        .unwrap()
        .real_current_minutes = 6;
    progress(&twitch, "expected", 2).await;
    let c = twitch.lock().await;
    assert_minutes(&c, "other", 0, 0);
    assert_minutes(&c, "expected", 2, 0);
}

async fn delayed_claim(server: &MockServer) -> Arc<Notify> {
    let requested = Arc::new(Notify::new());
    let ready = requested.clone();
    Mock::given(method("POST"))
        .respond_with(move |_: &wiremock::Request| {
            ready.notify_one();
            ResponseTemplate::new(200)
                .set_delay(Duration::from_millis(100))
                .set_body_json(json!([{"data":{"claimDropRewards":{"status":"ELIGIBLE_FOR_ALL"}}}]))
        })
        .mount(server)
        .await;
    requested
}

async fn reload_for_claims(twitch: &ClientRef, c: &mut TwitchClient) {
    c.set_self_arc(twitch.clone()).await;
    c.commit_inventory(c.inventory.clone()).await.unwrap();
    TwitchClient::stop_maintenance(c.mnt_task.take().unwrap()).await;
    c.change_state(State::GamesUpdate);
}

fn claim_event() -> Value {
    json!({"type":"drop-claim","data":{"drop_id":"expected","drop_instance_id":"instance"}})
}

#[tokio::test]
async fn manual_collection_keeps_the_instance_until_auto_claim_is_enabled() {
    let twitch = client();
    watching(&twitch).await;
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
            "data":{"claimDropRewards":{"status":"ELIGIBLE_FOR_ALL"}}
        }])))
        .expect(1)
        .mount(&server)
        .await;
    let mut claims = {
        let mut c = twitch.lock().await;
        c.gql_endpoint = server.uri();
        c.settings.write().set_auto_claim(false);
        c.settings.write().set_exclude(["game".to_owned()].into());
        c.change_state(State::Restart);
        c.subscribe_claims()
    };
    for _ in 0..2 {
        tokio::time::timeout(
            Duration::from_secs(1),
            TwitchClient::process_drops(&twitch, 42, &claim_event()),
        )
        .await
        .unwrap()
        .unwrap();
    }
    {
        let c = twitch.lock().await;
        let campaign = &c.inventory[0];
        assert_minutes(&c, "expected", 15, 0);
        assert!(c.drops["expected"].base.can_claim(campaign.ends_at));
        assert!(!c.drops["expected"].can_earn(&campaign.timed_drops));
        assert!(c.drops["other"].can_earn(&campaign.timed_drops));
        assert_eq!(c.state(), State::Restart);
        c.change_state(State::GamesUpdate);
    }
    TwitchClient::advance_to_wait(&twitch).await.unwrap();
    assert!(server.received_requests().await.unwrap().is_empty());
    assert!(claims.try_recv().is_err());
    {
        let mut c = twitch.lock().await;
        assert!(!c.drops["expected"].base.is_claimed);
        assert!(c.pending_claims.lock().is_empty());
        assert!(c.attempted_instances.is_empty());
        assert!(c.prepare_claim("expected", None).is_none());
        c.settings.write().set_auto_claim(true);
        c.change_state(State::GamesUpdate);
    }
    TwitchClient::advance_to_wait(&twitch).await.unwrap();
    assert!(twitch.lock().await.drops["expected"].base.is_claimed);
    assert_eq!(claims.try_recv().unwrap().claimed, 1);
    assert!(claims.try_recv().is_err());
}

#[tokio::test]
async fn manual_collection_waits_for_claim_before_unlocking_dependent_drops() {
    let twitch = client();
    watching(&twitch).await;
    let server = MockServer::start().await;
    {
        let mut c = twitch.lock().await;
        c.gql_endpoint = server.uri();
        c.settings.write().set_auto_claim(false);
        c.settings.write().set_priority(vec!["game".into()]);
        c.settings.write().set_exclude(Default::default());
        c.inventory[0]
            .timed_drops
            .get_mut("other")
            .unwrap()
            .base
            .precondition_drops
            .push("expected".into());
        c.change_state(State::Restart);
    }
    TwitchClient::process_drops(&twitch, 42, &claim_event())
        .await
        .unwrap();
    assert_eq!(twitch.lock().await.state(), State::GamesUpdate);
    TwitchClient::advance_to_wait(&twitch).await.unwrap();
    {
        let c = twitch.lock().await;
        assert_eq!(c.state(), State::Idle);
        assert!(c.wanted_games.is_empty());
        assert!(!c.inventory[0].can_earn(None));
        assert!(!c.drops["expected"].base.is_claimed);
    }
    let notification = json!({"type":"create-notification","data":{"notification":{
        "type":"user_drop_reward_reminder_notification","id":"reminder"
    }}});
    TwitchClient::process_notifications(&twitch, &notification)
        .await
        .unwrap();
    assert_eq!(twitch.lock().await.state(), State::InventoryFetch);
    assert!(server.received_requests().await.unwrap().is_empty());
}

// Drive the mock HTTP exchange in real time. Once the claim guard has been
// released, only the delay before polling the next drop should be skipped.
async fn skip_publication_delay(
    twitch: &ClientRef,
    handler: impl std::future::Future<Output = Result<()>>,
) {
    let settled = async {
        loop {
            {
                let c = twitch.lock().await;
                let instance = c.drops["expected"].base.claim_id.as_deref();
                if instance == Some("instance") && c.pending_claims.lock().is_empty() {
                    return;
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::select! {
        result = handler => panic!("handler ended before polling: {result:?}"),
        result = tokio::time::timeout(Duration::from_secs(2), settled) => result.unwrap(),
    }
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(4)).await;
    tokio::time::resume();
}

#[tokio::test]
async fn claim_event_preserves_unconfirmed_instance_for_inventory_reconciliation() {
    let twitch = client();
    watching(&twitch).await;
    let mut claims = twitch.lock().await.subscribe_claims();
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"errors":[{"message":"service error"}]}
        ])))
        .expect(1)
        .mount(&server)
        .await;
    {
        let mut c = twitch.lock().await;
        c.gql_endpoint = server.uri();
        c.stop_watching();
    }
    let message = claim_event();
    let handler = TwitchClient::process_drops(&twitch, 42, &message);
    tokio::pin!(handler);
    skip_publication_delay(&twitch, &mut handler).await;
    handler.await.unwrap();
    let c = twitch.lock().await;
    assert_eq!(
        c.drops["expected"].base.claim_id.as_deref(),
        Some("instance")
    );
    assert_eq!(
        c.campaigns["campaign"].timed_drops["expected"]
            .base
            .claim_id
            .as_deref(),
        Some("instance")
    );
    assert_eq!(c.state(), State::InventoryFetch);
    assert!(!c.drops["expected"].base.is_claimed);
    assert_minutes(&c, "expected", 0, 0);
    drop(c);
    tokio::time::timeout(
        Duration::from_secs(1),
        TwitchClient::process_drops(&twitch, 42, &claim_event()),
    )
    .await
    .expect("duplicate event before inventory reconciliation")
    .unwrap();
    assert!(claims.try_recv().is_err());
}

#[tokio::test]
async fn claim_event_confirms_all_lookups_before_polling_the_next_drop() {
    let twitch = client();
    watching(&twitch).await;
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(|request: &wiremock::Request| {
            let payload = request.body_json::<Value>().unwrap();
            let row = match payload[0]["operationName"].as_str().unwrap() {
                "DropsPage_ClaimDropRewards" => json!({"data":{
                    "claimDropRewards":{"status":"DROP_INSTANCE_ALREADY_CLAIMED"}
                }}),
                "DropCurrentSessionContext" => {
                    json!({"data":{"currentUser":{"dropCurrentSession":null}}})
                }
                _ => panic!("unexpected request"),
            };
            ResponseTemplate::new(200).set_body_json(json!([row]))
        })
        .mount(&server)
        .await;
    let restart = {
        let mut c = twitch.lock().await;
        c.gql_endpoint = server.uri();
        c.watching_restart.clone()
    };
    let restarted = restart.notified();
    let message = claim_event();
    let handler = TwitchClient::process_drops(&twitch, 42, &message);
    tokio::pin!(handler);
    skip_publication_delay(&twitch, &mut handler).await;
    {
        let c = twitch.lock().await;
        assert!(c.inventory[0].timed_drops["expected"].base.is_claimed);
        assert_eq!(c.claim_history().len(), 1);
        assert_eq!(c.claim_history()[0].at, None);
        assert!(
            c.campaigns["campaign"].timed_drops["expected"]
                .base
                .is_claimed
        );
        assert!(c.drops["expected"].base.is_claimed);
        assert_minutes(&c, "expected", 15, 0);
        assert_minutes(&c, "other", 0, 0);
    }
    let sent = server.received_requests().await.unwrap();
    assert_eq!(sent.len(), 1);
    let body = sent[0].body_json::<Value>().unwrap();
    assert_eq!(body[0]["variables"]["input"]["dropInstanceID"], "instance");
    tokio::time::timeout(Duration::from_secs(6), handler)
        .await
        .unwrap()
        .unwrap();
    tokio::time::timeout(Duration::from_secs(1), restarted)
        .await
        .unwrap();
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        requests[1].body_json::<Value>().unwrap()[0]["operationName"],
        "DropCurrentSessionContext"
    );
    tokio::time::timeout(
        Duration::from_secs(1),
        TwitchClient::process_drops(&twitch, 42, &message),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
}

#[tokio::test]
async fn claim_event_and_games_update_share_one_pending_claim() {
    let twitch = client();
    watching(&twitch).await;
    let server = MockServer::start().await;
    let requested = delayed_claim(&server).await;
    {
        let mut c = twitch.lock().await;
        c.gql_endpoint = server.uri();
        c.settings.write().set_exclude(["game".to_owned()].into());
        c.stop_watching();
    }
    let message = claim_event();
    let handler = TwitchClient::process_drops(&twitch, 42, &message);
    tokio::pin!(handler);
    tokio::select! {
        result = &mut handler => panic!("claim was skipped: {result:?}"),
        _ = requested.notified() => {},
        _ = tokio::time::sleep(Duration::from_secs(2)) => panic!("no immediate claim"),
    }
    {
        let mut c = twitch.try_lock().expect("claim holds the client lock");
        assert!(!c.drops["expected"].base.is_claimed);
        assert_eq!(
            c.drops["expected"].base.claim_id.as_deref(),
            Some("instance")
        );
        reload_for_claims(&twitch, &mut c).await;
    }
    tokio::time::timeout(Duration::from_secs(1), async {
        TwitchClient::process_drops(&twitch, 42, &message)
            .await
            .unwrap();
        TwitchClient::advance_to_wait(&twitch).await.unwrap();
    })
    .await
    .unwrap();
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
    skip_publication_delay(&twitch, &mut handler).await;
    handler.await.unwrap();
    assert!(twitch.lock().await.drops["expected"].base.is_claimed);
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

#[tokio::test]
async fn claim_event_ignores_unknown_expired_and_malformed_instances() {
    let twitch = client();
    watching(&twitch).await;
    let server = MockServer::start().await;
    {
        let mut c = twitch.lock().await;
        c.gql_endpoint = server.uri();
        c.stop_watching();
        c.inventory[0].ends_at = chrono::Utc::now() - chrono::Duration::hours(25);
    }
    let mut unknown = claim_event();
    unknown["data"]["drop_id"] = json!("unknown");
    let mut missing = claim_event();
    missing["data"]["drop_instance_id"] = json!("");
    for message in [unknown, missing, claim_event()] {
        tokio::time::timeout(
            Duration::from_secs(1),
            TwitchClient::process_drops(&twitch, 42, &message),
        )
        .await
        .unwrap()
        .unwrap();
    }
    assert!(server.received_requests().await.unwrap().is_empty());
    assert_eq!(twitch.lock().await.state(), State::Idle);
}

#[tokio::test]
async fn claim_event_late_confirmation_cannot_finish_a_replaced_instance() {
    let twitch = client();
    watching(&twitch).await;
    let mut claims = twitch.lock().await.subscribe_claims();
    let server = MockServer::start().await;
    let ready = delayed_claim(&server).await;
    {
        let mut c = twitch.lock().await;
        c.gql_endpoint = server.uri();
        c.stop_watching();
    }
    let message = claim_event();
    let update = async {
        tokio::time::timeout(Duration::from_secs(2), ready.notified())
            .await
            .unwrap();
        let mut c = twitch.lock().await;
        c.inventory[0]
            .timed_drops
            .get_mut("expected")
            .unwrap()
            .base
            .update_claim("new".into());
        c.sync_campaign(0);
    };
    let (result, ()) = tokio::join!(TwitchClient::process_drops(&twitch, 42, &message), update);
    result.unwrap();
    let c = twitch.lock().await;
    assert_eq!(c.drops["expected"].base.claim_id.as_deref(), Some("new"));
    assert!(!c.drops["expected"].base.is_claimed);
    assert_minutes(&c, "expected", 0, 0);
    assert!(claims.try_recv().is_err());
}

#[tokio::test]
async fn cancelled_claim_event_allows_inventory_to_reconcile_the_instance() {
    let twitch = client();
    watching(&twitch).await;
    let server = MockServer::start().await;
    let ready = delayed_claim(&server).await;
    {
        let mut c = twitch.lock().await;
        c.gql_endpoint = server.uri();
        c.settings.write().set_exclude(["game".to_owned()].into());
    }
    {
        let message = claim_event();
        tokio::select! {
            result = TwitchClient::process_drops(&twitch, 42, &message) => panic!("unexpected result: {result:?}"),
            _ = ready.notified() => {},
            _ = tokio::time::sleep(Duration::from_secs(2)) => panic!("claim was never started"),
        }
    }
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
    let reconciled = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"data":{"claimDropRewards":{"status":"DROP_INSTANCE_ALREADY_CLAIMED"}}}
        ])))
        .expect(1)
        .mount(&reconciled)
        .await;
    {
        let mut c = twitch.lock().await;
        assert!(!c.drops["expected"].base.is_claimed);
        c.gql_endpoint = reconciled.uri();
        reload_for_claims(&twitch, &mut c).await;
    }
    TwitchClient::advance_to_wait(&twitch).await.unwrap();
    assert!(twitch.lock().await.drops["expected"].base.is_claimed);
}

#[tokio::test]
async fn successful_claim_finishes_the_drop_in_all_lookups() {
    let twitch = client();
    watching(&twitch).await;
    let mut claims = twitch.lock().await.subscribe_claims();
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
            "data":{"claimDropRewards":{"status":"ELIGIBLE_FOR_ALL"}}
        }])))
        .expect(1)
        .mount(&server)
        .await;
    let mut c = twitch.lock().await;
    c.gql_endpoint = server.uri();
    c.settings.write().set_exclude(["game".to_owned()].into());
    let d = c.inventory[0].timed_drops.get_mut("expected").unwrap();
    d.base.update_claim("instance".into());
    d.extra_current_minutes = 1;
    c.change_state(State::GamesUpdate);
    drop(c);
    TwitchClient::advance_to_wait(&twitch).await.unwrap();
    let c = twitch.lock().await;
    assert!(c.drops["expected"].base.is_claimed);
    assert!(
        c.campaigns["campaign"].timed_drops["expected"]
            .base
            .is_claimed
    );
    assert_minutes(&c, "expected", 15, 0);
    assert_minutes(&c, "other", 0, 0);
    assert_eq!(
        claims.try_recv().unwrap(),
        ClaimedReward {
            game: "game".into(),
            reward: "chest".into(),
            claimed: 1,
            total: 2
        }
    );
    assert!(claims.try_recv().is_err());
}

#[tokio::test]
async fn inventory_reload_keeps_user_progress_and_merges_campaign_metadata() {
    let twitch = client();
    let server = MockServer::start().await;
    let mut active = campaign_data();
    active["timeBasedDrops"][0]["self"]["currentMinutesWatched"] = json!(8);
    let detail = campaign_data();
    let dashboard = json!([
        {"id":"campaign","status":"ACTIVE","name":"dashboard"},
        {"id":"new","status":"ACTIVE"}
    ]);
    Mock::given(method("POST"))
        .respond_with(move |request: &wiremock::Request| {
            let payload = request.body_json::<Value>().unwrap();
            let response = match payload[0]["operationName"].as_str().unwrap() {
                "Inventory" => json!([{"data":{"currentUser":{
                    "inventory":{"dropCampaignsInProgress":[active],"gameEventDrops":[]}
                }}}]),
                "ViewerDropsDashboard" => {
                    json!([{"data":{"currentUser":{"dropCampaigns":dashboard}}}])
                }
                "DropCampaignDetails" => Value::Array(
                    payload
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|op| {
                            let data = (op["variables"]["dropID"] == "campaign").then_some(&detail);
                            json!({"data":{"user":{"dropCampaign":data}}})
                        })
                        .collect(),
                ),
                _ => panic!("unexpected operation"),
            };
            ResponseTemplate::new(200).set_body_json(response)
        })
        .expect(3)
        .mount(&server)
        .await;
    let mut c = twitch.lock().await;
    c.gql_endpoint = server.uri();
    c.set_self_arc(twitch.clone()).await;
    authenticate(&c);
    for id in ["expected", "gone"] {
        c.drop_progress
            .write()
            .insert(id.into(), DropProgress::new(id.into(), 7, 4, 15));
    }
    c.fetch_inventory().await.unwrap();
    TwitchClient::stop_maintenance(c.mnt_task.take().unwrap()).await;
    c.self_arc.write().await.take();
    assert_minutes(&c, "expected", 8, 0);
    assert_eq!(c.inventory[0].name, "dashboard");
    let progress = c.drop_progress.read();
    assert_eq!(progress["expected"].current_minutes, 8);
    assert!(!progress.contains_key("gone"));
}

#[tokio::test]
async fn single_campaign_details_survive_graphql_unwrapping() {
    let twitch = client();
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"data":{"user":{"dropCampaign":campaign_data()}}}
        ])))
        .expect(1)
        .mount(&server)
        .await;
    let mut c = twitch.lock().await;
    c.gql_endpoint = server.uri();
    authenticate(&c);
    let data = c
        .fetch_campaigns(vec![(
            "campaign".into(),
            json!({"id":"campaign","name":"dashboard"}),
        )])
        .await
        .unwrap();
    assert_eq!(data["campaign"]["timeBasedDrops"][0]["id"], "expected");
    assert_eq!(data["campaign"]["name"], "dashboard");
    let req = server.received_requests().await.unwrap();
    assert_eq!(
        req[0].body_json::<Value>().unwrap()[0]["variables"]["channelLogin"],
        "42"
    );
}

#[tokio::test]
async fn older_graphql_reply_cannot_overwrite_in_flight_websocket_progress() {
    let twitch = client();
    watching(&twitch).await;
    let server = MockServer::start().await;
    let requested = Arc::new(Notify::new());
    let ready = requested.clone();
    Mock::given(method("POST"))
        .respond_with(move |_: &wiremock::Request| {
            ready.notify_one();
            ResponseTemplate::new(200)
                .set_body_json(json!([{"data":{"currentUser":{"dropCurrentSession":{
                     "dropID":"expected","currentMinutesWatched":2
                }}}}]))
                .set_delay(Duration::from_millis(50))
        })
        .expect(1)
        .mount(&server)
        .await;
    let ch = {
        let mut c = twitch.lock().await;
        c.gql_endpoint = server.uri();
        c.channels[&7].clone()
    };
    let mut request = Box::pin(TwitchClient::refresh_watch_progress(&twitch, 7, &ch));
    tokio::select! {
        _=&mut request=>panic!("request finished before update"),
        _=requested.notified()=>{}
    }
    progress(&twitch, "expected", 3).await;
    request.await;
    let c = twitch.lock().await;
    assert_eq!(c.drops["expected"].real_current_minutes, 3);
    assert_minutes(&c, "expected", 3, 0);
}

#[tokio::test]
async fn reported_progress_is_clamped_and_uses_the_inventory_goal() {
    let twitch = client();
    watching(&twitch).await;
    progress(&twitch, "other", 20).await;
    let c = twitch.lock().await;
    assert_eq!(*c.watching_channel.read(), Some(7));
    assert_eq!(c.drop_progress.read()["other"].required_minutes, 30);
    assert_minutes(&c, "expected", 15, 0);
    assert_minutes(&c, "other", 20, 0);
}

#[tokio::test]
async fn live_progress_cannot_advance_a_locked_drop() {
    let twitch = client();
    watching(&twitch).await;
    twitch.lock().await.inventory[0]
        .timed_drops
        .get_mut("other")
        .unwrap()
        .base
        .precondition_drops
        .push("expected".into());
    progress(&twitch, "expected", 12).await;
    let c = twitch.lock().await;
    assert_minutes(&c, "expected", 12, 0);
    assert_minutes(&c, "other", 0, 0);
}

#[tokio::test]
async fn campaign_correction_clamps_each_sibling_at_zero() {
    let twitch = client();
    watching(&twitch).await;
    let mut c = twitch.lock().await;
    let campaign = &mut c.inventory[0];
    campaign
        .timed_drops
        .get_mut("expected")
        .unwrap()
        .real_current_minutes = 6;
    campaign.update_real_minutes(-4);
    assert_eq!(campaign.timed_drops["expected"].real_current_minutes, 2);
    assert_eq!(campaign.timed_drops["other"].real_current_minutes, 0);
}

#[tokio::test]
async fn missing_progress_field_cannot_reset_a_drop() {
    let twitch = client();
    watching(&twitch).await;
    progress(&twitch, "expected", 4).await;
    let incomplete = json!({"type":"drop-progress","data":{"drop_id":"expected"}});
    TwitchClient::process_drops(&twitch, 42, &incomplete)
        .await
        .unwrap();
    let c = twitch.lock().await;
    assert_eq!(
        c.inventory[0].timed_drops["expected"].real_current_minutes,
        4
    );
    assert_eq!(c.drop_progress.read()["expected"].current_minutes, 4);
}

#[tokio::test]
async fn prerequisite_without_its_own_reward_can_still_earn_minutes() {
    let twitch = client();
    watching(&twitch).await;
    {
        let mut c = twitch.lock().await;
        let drops = &mut c.inventory[0].timed_drops;
        drops.get_mut("expected").unwrap().base.benefits.clear();
        drops
            .get_mut("other")
            .unwrap()
            .base
            .precondition_drops
            .push("expected".into());
    }
    progress(&twitch, "expected", 4).await;
    let c = twitch.lock().await;
    assert_minutes(&c, "expected", 4, 0);
}
