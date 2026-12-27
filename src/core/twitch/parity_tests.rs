use super::*;
use crate::constants::{PriorityMode, MAX_CHANNELS};
use crate::core::channel::Stream;
use crate::core::inventory::AclChannel;
use crate::settings::Settings;
use crate::utils::Game;
use serde_json::{json, Value};
use tokio::sync::Mutex;
use wiremock::{matchers::method, Mock, MockServer, Request, ResponseTemplate};

type ClientRef = Arc<Mutex<TwitchClient>>;

fn client() -> ClientRef {
    let mut settings = Settings::load();
    settings.set_exclude(HashSet::new());
    settings.set_priority(Vec::new());
    settings.set_priority_mode(PriorityMode::EndingSoonest);
    settings.set_available_drops_check(false);
    Arc::new(Mutex::new(TwitchClient::new("unused".into(), settings)))
}

fn online(twitch: &ClientRef, id: i64, login: &str, game: Game, acl: bool) -> Arc<Mutex<Channel>> {
    let mut ch = Channel::new(twitch.clone(), id, login.into(), None, acl);
    ch.set_stream(Stream::new(
        Arc::new(RwLock::new(ch.clone())),
        1,
        Some(game),
        id,
        "live".into(),
        true,
    ));
    Arc::new(Mutex::new(ch))
}

#[tokio::test]
async fn watchability_distinguishes_wanted_games_from_special_campaigns() {
    let twitch = client();
    let channel = drop_tests::watching(&twitch).await;
    let stream = channel.stream.as_ref().unwrap();
    let mut c = twitch.lock().await;
    stream.write().game = Some(Game::new(42, "different display name".into()));
    assert!(c.can_watch(&channel));

    let wanted = c.wanted_games.pop().unwrap();
    assert!(!c.can_watch(&channel));
    c.wanted_games.push(wanted);
    stream.write().drops_enabled = false;
    assert!(!c.can_watch(&channel));
    stream.write().game = None;
    c.inventory[0].game.id = 509663;
    assert!(c.can_watch(&channel));

    c.inventory[0].allowed_channels.push(AclChannel {
        id: channel.id + 1,
        login: "someone_else".into(),
        display_name: None,
    });
    assert!(!c.can_watch(&channel));
    c.channels.clear();
    c.clear_inventory();
}

#[tokio::test]
async fn partial_cleanup_keeps_wanted_streams_and_acl_channels() {
    let twitch = client();
    {
        let mut c = twitch.lock().await;
        let wanted = Game::new(42, "game".into());
        let other = Game::new(13, "other".into());
        c.wanted_games.push(wanted.clone());
        c.channels
            .insert(1, online(&twitch, 1, "wanted", wanted, false));
        c.channels
            .insert(2, online(&twitch, 2, "unwanted", other.clone(), false));
        c.channels
            .insert(3, online(&twitch, 3, "allowed", other, true));
        c.channels.insert(
            4,
            Arc::new(Mutex::new(Channel::new(
                twitch.clone(),
                4,
                "offline".into(),
                None,
                false,
            ))),
        );
        c.change_state(State::ChannelsCleanup);
    }
    TwitchClient::advance_to_wait(&twitch).await.unwrap();
    let c = twitch.lock().await;
    assert_eq!(
        c.channels.keys().copied().collect::<HashSet<_>>(),
        HashSet::from([1, 3])
    );
}

#[tokio::test]
async fn full_progress_preserves_channel_and_state_until_claim() {
    let twitch = client();
    drop_tests::watching(&twitch).await;
    twitch.lock().await.change_state(State::Restart);
    let msg =
        json!({"type":"drop-progress","data":{"drop_id":"expected","current_progress_min":15}});
    let signal = twitch.lock().await.state_change.clone();
    let changed = signal.notified();
    TwitchClient::process_drops(&twitch, 42, &msg)
        .await
        .unwrap();
    let c = twitch.lock().await;
    assert_eq!(*c.watching_channel.read(), Some(7));
    assert!(c.drop_progress.read()["expected"].is_complete());
    assert!(!c.drops["expected"].base.is_claimed);
    assert!(tokio::time::timeout(Duration::from_millis(10), changed)
        .await
        .is_err());
}

#[tokio::test]
async fn fallback_uses_game_priority_instead_of_the_broadcaster_name() {
    let twitch = client();
    drop_tests::watching(&twitch).await;
    {
        let mut c = twitch.lock().await;
        c.stop_watching();
        c.settings
            .write()
            .set_priority_mode(PriorityMode::PriorityOnly);
        c.settings.write().set_priority(vec!["game".into()]);
        c.channels.insert(
            9,
            online(&twitch, 9, "game", Game::new(9, "other".into()), false),
        );
    }
    assert_eq!(
        TwitchClient::watch_target(&twitch).await.map(|(id, _)| id),
        Some(7)
    );
}

#[tokio::test]
async fn fallback_does_not_pick_a_popular_ineligible_stream() {
    let twitch = client();
    drop_tests::watching(&twitch).await;
    {
        let mut c = twitch.lock().await;
        c.stop_watching();
        c.channels.insert(
            900,
            online(&twitch, 900, "popular", Game::new(9, "other".into()), false),
        );
    }
    assert_eq!(
        TwitchClient::watch_target(&twitch).await.map(|(id, _)| id),
        Some(7)
    );
}

#[test]
fn game_ranking_keeps_the_first_matching_campaign_without_reordering_inventory() {
    let twitch = client();
    let mut c = twitch.try_lock().unwrap();
    c.settings.write().set_priority(vec!["PINNED".into()]);
    let now = chrono::Utc::now();
    for (id, name, hours) in [
        (1, "later", 3),
        (2, "same deadline", 1),
        (1, "earlier", 1),
        (3, "pinned", 4),
    ] {
        let mut data = drop_tests::campaign_data();
        data["id"] = json!(name);
        data["game"] = json!({"id":id,"displayName":name});
        data["endAt"] = json!(now + chrono::Duration::hours(hours));
        c.inventory
            .push(DropsCampaign::new(twitch.clone(), &data, HashMap::new()).unwrap());
    }
    c.update_wanted_games();
    let names = c
        .wanted_games
        .iter()
        .map(|g| g.name.as_str())
        .collect::<Vec<_>>();
    assert_eq!(names, ["pinned", "same deadline", "earlier"]);
    assert_eq!(c.inventory[0].id, "later");
    assert_eq!(c.inventory.len(), 4);
    c.clear_inventory();
}

#[tokio::test]
async fn games_update_excludes_finished_unlinked_and_later_campaigns() {
    let twitch = client();
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"data":{"game":{"streams":{"edges":[]}}}}
        ])))
        .mount(&server)
        .await;
    let mut inventory = Vec::new();
    for (id, name) in ["ready", "unlinked", "later", "finished", "soon"]
        .iter()
        .enumerate()
    {
        let mut data = drop_tests::campaign_data();
        data["game"] = json!({"id":id+1,"displayName":name});
        data["id"] = json!(name);
        match *name {
            "unlinked" => data["self"]["isAccountConnected"] = json!(false),
            "later" => data["startAt"] = json!(chrono::Utc::now() + chrono::Duration::hours(2)),
            "finished" => {
                for d in data["timeBasedDrops"].as_array_mut().unwrap() {
                    d["self"]["isClaimed"] = json!(true);
                }
            }
            "soon" => data["startAt"] = json!(chrono::Utc::now() + chrono::Duration::minutes(20)),
            _ => {}
        }
        inventory.push(DropsCampaign::new(twitch.clone(), &data, HashMap::new()).unwrap());
    }
    {
        let mut c = twitch.lock().await;
        c.gql_endpoint = server.uri();
        c.inventory = inventory;
        c.change_state(State::GamesUpdate);
    }
    TwitchClient::advance_to_wait(&twitch).await.unwrap();
    let c = twitch.lock().await;
    let games: HashSet<_> = c.wanted_games.iter().map(|g| g.name.as_str()).collect();
    assert_eq!(games, HashSet::from(["ready", "soon"]));
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
}

#[tokio::test]
async fn blocked_or_rewardless_drops_cannot_make_a_campaign_watchable() {
    let twitch = client();
    let mut data = drop_tests::campaign_data();
    data["timeBasedDrops"][0]["preconditionDrops"] = json!([{"id":"other"}]);
    data["timeBasedDrops"][1]["endAt"] = json!(chrono::Utc::now() - chrono::Duration::minutes(1));
    let campaign = DropsCampaign::new(twitch.clone(), &data, HashMap::new()).unwrap();
    assert!(!campaign.can_earn(None));
    let mut data = drop_tests::campaign_data();
    for drop in data["timeBasedDrops"].as_array_mut().unwrap() {
        drop["benefitEdges"] = json!([]);
    }
    let campaign = DropsCampaign::new(twitch, &data, HashMap::new()).unwrap();
    assert!(!campaign.can_earn(None));
}

#[tokio::test]
async fn future_eligibility_excludes_ineligible_drops_and_accounts() {
    let twitch = client();
    let mut campaign =
        DropsCampaign::new(twitch, &drop_tests::campaign_data(), HashMap::new()).unwrap();
    let stamp = chrono::Utc::now() + chrono::Duration::hours(1);
    campaign.linked = false;
    assert!(!campaign.can_earn_within(stamp));
    campaign.linked = true;
    campaign
        .timed_drops
        .get_mut("expected")
        .unwrap()
        .base
        .is_claimed = true;
    campaign
        .timed_drops
        .get_mut("other")
        .unwrap()
        .required_minutes = 0;
    assert!(!campaign.can_earn_within(stamp));
}

#[tokio::test]
async fn availability_check_ignores_missing_stream_but_still_checks_the_allowlist() {
    let twitch = client();
    let mut campaign =
        DropsCampaign::new(twitch.clone(), &drop_tests::campaign_data(), HashMap::new()).unwrap();
    campaign.allowed_channels.push(AclChannel {
        id: 7,
        login: "allowed".into(),
        display_name: None,
    });
    let allowed = Channel::new(twitch.clone(), 7, "allowed".into(), None, true);
    let other = Channel::new(twitch, 8, "other".into(), None, true);
    assert!(campaign.can_earn_channel(&allowed, true));
    assert!(!campaign.can_earn_channel(&allowed, false));
    assert!(!campaign.can_earn_channel(&other, true));
}

#[tokio::test]
async fn channel_limit_applies_after_checking_all_distinct_allowed_streams() {
    let twitch = client();
    let server = MockServer::start().await;
    let last = MAX_CHANNELS as i64 + 1;
    Mock::given(method("POST"))
        .respond_with(move |req: &Request| {
            let operations = req.body_json::<Vec<Value>>().unwrap();
            let rows: Vec<_> = operations
                .iter()
                .map(|op| {
                    let login = op["variables"]["channel"].as_str().unwrap();
                    let id = login.parse::<i64>().unwrap();
                    let stream = (id == last).then(|| json!({"id":1,"viewersCount":100}));
                    json!({"data":{"user":{
                        "id": id,
                        "stream": stream,
                        "broadcastSettings":{"game":{"id":"42","displayName":"game"}}
                    }}})
                })
                .collect();
            ResponseTemplate::new(200).set_body_json(rows)
        })
        .mount(&server)
        .await;
    let mut campaign =
        DropsCampaign::new(twitch.clone(), &drop_tests::campaign_data(), HashMap::new()).unwrap();
    for id in std::iter::once(1).chain(1..=last) {
        campaign.allowed_channels.push(AclChannel {
            id,
            login: id.to_string(),
            display_name: None,
        });
    }
    {
        let mut c = twitch.lock().await;
        c.gql_endpoint = server.uri();
        c.gql_limiter = Arc::new(RateLimiter::new(100, 1));
        c.wanted_games.push(campaign.game.clone());
        c.inventory.push(campaign);
        c.change_state(State::ChannelsFetch);
    }
    TwitchClient::advance_to_wait(&twitch).await.unwrap();
    // Scanning 200 channels can use up Tokio's cooperative budget. Yield before
    // the final checks so Wiremock's synchronous Drop can poll its async locks.
    tokio::task::yield_now().await;
    let c = twitch.lock().await;
    assert!(
        c.channels.contains_key(&last),
        "the only live channel was discarded"
    );
    assert!(c.can_watch(&*c.channels[&last].lock().await));
    assert_eq!(c.channels.len(), MAX_CHANNELS);
    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        requests
            .iter()
            .map(|req| req.body_json::<Vec<Value>>().unwrap().len())
            .sum::<usize>(),
        last as usize
    );
}

#[tokio::test]
async fn null_stream_stays_offline_and_is_not_queried_for_drops() {
    let twitch = client();
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"data":{"user":{
                "id":"7", "stream":null,
                "broadcastSettings":{"game":{"id":"42","name":"game"}}
            }}}
        ])))
        .mount(&server)
        .await;
    let mut channels = [online(
        &twitch,
        7,
        "allowed",
        Game::new(42, "game".into()),
        true,
    )];
    let transport = {
        let mut c = twitch.lock().await;
        c.gql_endpoint = server.uri();
        c.gql_transport().await.unwrap()
    };
    transport
        .bulk_check_online(&twitch, &mut channels, true)
        .await
        .unwrap();
    assert!(channels[0].lock().await.offline());
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

#[tokio::test]
async fn directory_duplicates_do_not_replace_allowed_channels() {
    let twitch = client();
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"data":{"game":{"streams":{"edges":[{"node":{
                "broadcaster":{"id":"7","login":"allowed"},
                "id":1,"game":{"id":"42","name":"game"},"viewersCount":1
            }}]}}}}
        ])))
        .mount(&server)
        .await;
    drop_tests::watching(&twitch).await;
    {
        let mut c = twitch.lock().await;
        c.gql_endpoint = server.uri();
        c.channels.get(&7).unwrap().lock().await.acl_based = true;
        c.change_state(State::ChannelsFetch);
    }
    TwitchClient::advance_to_wait(&twitch).await.unwrap();
    let c = twitch.lock().await;
    assert!(c.channels[&7].lock().await.acl_based);
}

#[tokio::test]
async fn game_priority_applies_to_namesake_channels_in_the_fallback_scorer() {
    let twitch = client();
    let channel = online(&twitch, 7, "other", Game::new(42, "game".into()), false);
    let priority = Channel::get_watch_priority(
        7,
        &channel,
        &HashMap::new(),
        &HashSet::from(["other".to_owned()]),
        &["game".to_owned()],
        PriorityMode::PriorityOnly,
    )
    .await;
    assert!(priority.is_some());
    assert!(Channel::get_watch_priority(
        7,
        &channel,
        &HashMap::new(),
        &HashSet::from(["game".to_owned()]),
        &[],
        PriorityMode::EndingSoonest
    )
    .await
    .is_none());
}

#[test]
fn first_drop_skips_ineligible_campaigns_and_zero_minute_rewards() {
    let mut campaign =
        DropsCampaign::new(client(), &drop_tests::campaign_data(), HashMap::new()).unwrap();
    assert_eq!(campaign.first_drop().unwrap().base.id, "expected");
    campaign
        .timed_drops
        .get_mut("expected")
        .unwrap()
        .required_minutes = 0;
    assert_eq!(campaign.first_drop().unwrap().base.id, "other");
    campaign.linked = false;
    assert!(campaign.first_drop().is_none());
}

#[tokio::test]
async fn switching_preserves_allowlist_and_viewer_order_for_the_same_game() {
    let twitch = client();
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"data":{"sendSpadeEvents":{"statusCode":204}}}
        ])))
        .mount(&server)
        .await;
    drop_tests::watching(&twitch).await;
    let preferred = {
        let mut c = twitch.lock().await;
        c.stop_watching();
        c.gql_endpoint = server.uri();
        let game = c.wanted_games[0].clone();
        for id in [8, 9] {
            c.channels
                .insert(id, online(&twitch, id, "candidate", game.clone(), false));
        }
        let ids: Vec<_> = c.channels.keys().copied().collect();
        for (id, acl, viewers) in [(ids[0], false, 100), (ids[1], true, 1), (ids[2], true, 5)] {
            let mut ch = c.channels[&id].lock().await;
            ch.acl_based = acl;
            ch.stream.as_ref().unwrap().write().viewers = viewers;
        }
        ids[2]
    };
    TwitchClient::switch_channel(&twitch).await;
    assert_eq!(
        *twitch.lock().await.watching_channel.read(),
        Some(preferred)
    );
}

#[tokio::test]
async fn linked_only_sessions_remove_unlinked_badges_before_indexing_and_claims() {
    for mode in [PriorityMode::PriorityOnly, PriorityMode::EndingSoonest] {
        let mut settings = Settings::load();
        settings.set_priority_mode(mode);
        settings.set_priority(vec!["game".into()]);
        settings.set_enable_badges_emotes(true);
        let twitch = Arc::new(Mutex::new(
            TwitchClient::new("unused".into(), settings).linked_only(),
        ));
        let mut data = drop_tests::campaign_data();
        data["self"]["isAccountConnected"] = json!(false);
        data["timeBasedDrops"][0]["benefitEdges"][0]["benefit"]["distributionType"] =
            json!("BADGE");
        data["timeBasedDrops"][0]["self"]["dropInstanceID"] = json!("instance");
        let unlinked = DropsCampaign::new(twitch.clone(), &data, HashMap::new()).unwrap();
        assert!(unlinked.eligible());
        let mut c = twitch.lock().await;
        c.set_self_arc(twitch.clone()).await;
        c.commit_inventory(vec![unlinked]).await.unwrap();
        assert_eq!(c.campaign_catalog().count(), 1);
        assert!(!c.campaign_catalog().next().unwrap().linked);
        assert!(c.inventory.is_empty());
        assert!(c.drops.is_empty());
        assert!(c.campaigns.is_empty());
        let linked =
            DropsCampaign::new(twitch.clone(), &drop_tests::campaign_data(), HashMap::new())
                .unwrap();
        c.commit_inventory(vec![linked]).await.unwrap();
        assert_eq!(c.campaign_catalog().count(), 1);
        assert!(c.campaign_catalog().next().unwrap().linked);
        assert!(c.drops.contains_key("expected"));
        TwitchClient::stop_maintenance(c.mnt_task.take().unwrap()).await;
        c.self_arc.write().await.take();
    }
}

#[tokio::test]
async fn changing_priority_modes_rebuilds_the_order_of_linked_games() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"data":{"game":{"streams":{"edges":[]}}}}
        ])))
        .expect(6)
        .mount(&server)
        .await;
    let mut settings = Settings::load();
    settings.set_priority(vec!["unlinked".into(), "top".into(), "next".into()]);
    settings.set_exclude(Default::default());
    let twitch = Arc::new(Mutex::new(
        TwitchClient::new("unused".into(), settings).linked_only(),
    ));
    let mut inventory = Vec::new();
    for (i, name) in ["next", "later", "soon", "top", "unlinked"]
        .iter()
        .enumerate()
    {
        let mut data = drop_tests::campaign_data();
        data["game"] = json!({"id":i+1,"displayName":name});
        data["id"] = json!(name);
        data["endAt"] = json!(
            chrono::Utc::now() + chrono::Duration::hours(if *name == "soon" { 1 } else { 2 })
        );
        data["self"]["isAccountConnected"] = json!(*name != "unlinked");
        for d in data["timeBasedDrops"].as_array_mut().unwrap() {
            d["id"] = json!(format!("{name}-{}", d["id"].as_str().unwrap()));
        }
        inventory.push(DropsCampaign::new(twitch.clone(), &data, HashMap::new()).unwrap());
    }
    {
        let mut c = twitch.lock().await;
        c.set_self_arc(twitch.clone()).await;
        c.gql_endpoint = server.uri();
        c.gql_limiter.spawn_reset_task();
        c.commit_inventory(inventory).await.unwrap();
    }
    for (mode, expected) in [
        (
            PriorityMode::EndingSoonest,
            vec!["top", "next", "soon", "later"],
        ),
        (PriorityMode::PriorityOnly, vec!["top", "next"]),
    ] {
        {
            let c = twitch.lock().await;
            c.settings.write().set_priority_mode(mode);
            c.change_state(State::GamesUpdate);
        }
        TwitchClient::advance_to_wait(&twitch).await.unwrap();
        let c = twitch.lock().await;
        assert_eq!(
            c.wanted_games
                .iter()
                .map(|g| g.name.as_str())
                .collect::<Vec<_>>(),
            expected
        );
    }
    let mut c = twitch.lock().await;
    TwitchClient::stop_maintenance(c.mnt_task.take().unwrap()).await;
    c.self_arc.write().await.take();
}

#[tokio::test]
async fn manual_choice_overrides_ranking_once_and_sends_the_watch_payload() {
    let twitch = client();
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"data":{"sendSpadeEvents":{"statusCode":204}}}
        ])))
        .expect(2)
        .mount(&server)
        .await;
    drop_tests::watching(&twitch).await;
    {
        let mut c = twitch.lock().await;
        c.change_state(State::Restart);
        c.gql_endpoint = server.uri();
        c.channels[&7].try_lock().unwrap().acl_based = true;
        let game = c.wanted_games[0].clone();
        c.channels
            .insert(8, online(&twitch, 8, "manual", game, false));
        assert!(!c.request_channel(7));
        assert!(c.request_channel(8));
        assert_eq!(c.state(), State::ChannelSwitch);
    }
    assert_eq!(TwitchClient::switch_channel(&twitch).await, State::Restart);
    assert_eq!(*twitch.lock().await.watching_channel.read(), Some(8));
    TwitchClient::switch_channel(&twitch).await;
    assert_eq!(*twitch.lock().await.watching_channel.read(), Some(7));
}

#[tokio::test]
async fn manual_choice_rechecks_eligibility_and_does_not_preempt_a_refresh() {
    let twitch = client();
    drop_tests::watching(&twitch).await;
    {
        let mut c = twitch.lock().await;
        let game = c.wanted_games[0].clone();
        let other = online(&twitch, 8, "manual", game, false);
        c.channels.insert(8, other.clone());
        c.change_state(State::InventoryFetch);
        assert!(!c.request_channel(8));
        assert_eq!(c.state(), State::InventoryFetch);
        c.change_state(State::Restart);
        assert!(!c.request_channel(999));
        let guard = other.try_lock().unwrap();
        assert!(!c.request_channel(8));
        drop(guard);
        assert!(c.request_channel(8));
        other.try_lock().unwrap().stream = None;
    }
    assert_eq!(TwitchClient::switch_channel(&twitch).await, State::Restart);
    let c = twitch.lock().await;
    assert_eq!(*c.watching_channel.read(), Some(7));
    c.change_state(State::Restart);
    assert!(!c.request_channel(8));
}

#[tokio::test]
async fn login_waiter_allows_the_writer_to_publish_and_wake_it() {
    let c = TwitchClient::new("unused".into(), Settings::load());
    let waiting = c.wait_until_login();
    tokio::pin!(waiting);
    assert!(futures::poll!(&mut waiting).is_pending());
    {
        let mut auth = c
            .auth_state
            .try_write()
            .expect("login waiter blocked authentication");
        auth.user_id = Some(42);
        auth.access_token = Some("fixture".into());
        auth.notify_logged_in();
    }
    assert!(futures::poll!(&mut waiting).is_ready());
    assert!(futures::poll!(Box::pin(c.wait_until_login())).is_ready());
}

#[tokio::test]
async fn implicit_campaign_lookup_is_safe_on_the_runtime_and_when_channel_is_busy() {
    let twitch = client();
    drop_tests::watching(&twitch).await;
    let client = twitch.lock().await;
    let campaign = client.get_active_campaign(None).unwrap();
    assert_eq!(campaign.id, client.inventory[0].id);
    let _busy = client.channels[&7].try_lock().unwrap();
    assert!(client.get_active_campaign(None).is_none());
}

#[tokio::test]
async fn verified_authentication_wakes_existing_subscribers() {
    let mut client = TwitchClient::new("unused".into(), Settings::load());
    let prior = client.auth_state.read().clone();
    let waiting = prior.wait_until_logged_in();
    tokio::pin!(waiting);
    assert!(futures::poll!(&mut waiting).is_pending());
    {
        let mut auth = client.auth_state.write();
        auth.device_id = Some("device".into());
        auth.user_id = Some(42);
        auth.access_token = Some("fixture".into());
    }
    assert!(client.get_auth().await.unwrap().is_logged_in());
    assert!(futures::poll!(&mut waiting).is_ready());
}

#[tokio::test]
async fn channel_discovery_overlaps_batches_and_cancels_without_detached_requests() {
    let twitch = client();
    let server = MockServer::start().await;
    let (sent, mut calls) = tokio::sync::mpsc::unbounded_channel();
    Mock::given(method("POST"))
        .respond_with(move |req: &Request| {
            let ops = req.body_json::<Vec<Value>>().unwrap();
            sent.send(ops.len()).unwrap();
            ResponseTemplate::new(200).set_delay(Duration::from_secs(30))
        })
        .mount(&server)
        .await;
    let transport = {
        let mut c = twitch.lock().await;
        c.gql_endpoint = server.uri();
        c.gql_limiter = Arc::new(RateLimiter::new(100, 1));
        c.gql_transport().await.unwrap()
    };
    let mut channels: Vec<_> = (1..=120)
        .map(|id| {
            Arc::new(Mutex::new(Channel::new(
                twitch.clone(),
                id,
                id.to_string(),
                None,
                true,
            )))
        })
        .collect();
    {
        let check = transport.bulk_check_online(&twitch, &mut channels, false);
        tokio::pin!(check);
        tokio::select! {
            _ = &mut check => panic!("unexpected response"),
            result = tokio::time::timeout(Duration::from_secs(2),async {
                for _ in 0..5 {
                    assert_eq!(calls.recv().await,Some(20));
                }
            }) => result.expect("independent channel batches ran sequentially"),
        }
    }
    assert!(
        tokio::time::timeout(Duration::from_millis(100), calls.recv())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn out_of_order_batches_preserve_online_status_and_per_channel_drops() {
    let twitch = client();
    drop_tests::watching(&twitch).await;
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(|req: &Request| {
            let ops = req.body_json::<Vec<Value>>().unwrap();
            assert!((1..=20).contains(&ops.len()));
            let mut rows = Vec::new();
            for op in &ops {
                if let Some(login) = op["variables"]["channel"].as_str() {
                    let id = login.parse::<i64>().unwrap();
                    let stream = (id != 1).then(|| json!({"id":id,"viewersCount":id}));
                    rows.push(json!({"data":{"user":{"id":login, "stream":stream, "broadcastSettings":{}}}}));
                } else {
                    let id = op["variables"]["channelID"].as_str().unwrap();
                    assert_ne!(id,"1");
                    let drops = (id == "42").then(|| json!([{"id":"campaign"}]));
                    rows.push(json!({"data":{"channel":{"id":id,"viewerDropCampaigns":drops}}}));
                }
            }
            let delay = if ops.len() == 20 { 60 } else { 0 };
            ResponseTemplate::new(200).set_delay(Duration::from_millis(delay)).set_body_json(rows)
        })
        .expect(6)
        .mount(&server).await;
    let transport = {
        let mut c = twitch.lock().await;
        c.settings.write().set_available_drops_check(true);
        c.gql_endpoint = server.uri();
        c.gql_limiter = Arc::new(RateLimiter::new(10, 1));
        c.gql_transport().await.unwrap()
    };
    let mut channels: Vec<_> = (1..=42)
        .map(|id| {
            Arc::new(Mutex::new(Channel::new(
                twitch.clone(),
                id,
                id.to_string(),
                None,
                true,
            )))
        })
        .collect();
    transport
        .bulk_check_online(&twitch, &mut channels, true)
        .await
        .unwrap();
    for channel in channels {
        let channel = channel.lock().await;
        assert_eq!(channel.viewers(), (channel.id != 1).then_some(channel.id));
        assert_eq!(channel.drops_enabled(), channel.id == 42);
    }
}
