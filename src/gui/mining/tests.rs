use super::*;
use crate::inventory::{Filter, Inventory};
use serde_json::json;
use twitch_miner::core::{channel::Channel, inventory::DropsCampaign};
use wiremock::{matchers::method, Mock, MockServer, ResponseTemplate};

const LIMIT: Duration = Duration::from_secs(2);

async fn release(twitch: &Client) {
    let shutdown = twitch.lock().await.shutdown();
    shutdown.await.unwrap();
}

fn worker() -> (Miner, mpsc::Receiver<Command>, oneshot::Receiver<()>) {
    let (reload, commands) = mpsc::channel(1);
    let (stop, cancel) = oneshot::channel();
    (
        Miner::Active {
            session: Session {
                commands: reload,
                _stop: stop,
            },
            status: "Starting".into(),
            connected: false,
            current: None,
        },
        commands,
        cancel,
    )
}

#[test]
fn linked_pins_only_the_mined_campaign_and_restores_deadlines_on_switch_or_stop() {
    let now = chrono::DateTime::from_timestamp(1_800_000_000, 0).unwrap();
    let campaign = |id: &str, game: &str, hours| model::Campaign {
        id: id.into(),
        game: game.into(),
        name: id.into(),
        status: "Active".into(),
        linked: true,
        cover: None,
        link_url: String::new(),
        starts_at: now,
        ends_at: now + chrono::Duration::hours(hours),
        drops: vec![Reward {
            required: 30,
            ..Default::default()
        }],
    };
    let data = Dashboard {
        campaigns: vec![
            campaign("early", "ARC Raiders", 1),
            campaign("sibling", "Escape from Tarkov", 2),
            campaign("live", "Escape from Tarkov", 5),
        ],
        history: Default::default(),
        updated_at: String::new(),
    };
    let update = |id: Option<&str>, inventory| {
        Event::Changed(Update {
            current: id.map(|id| {
                Box::new(NowMining {
                    campaign_id: id.into(),
                    game: "Escape from Tarkov".into(),
                    channel: "channel".into(),
                    reward: Reward::default(),
                })
            }),
            inventory,
            channels: vec![],
            status: String::new(),
            failed: false,
            refreshing: false,
        })
    };
    fn ids(inventory: &Inventory) -> Vec<&str> {
        inventory.visible().map(|c| c.id.as_str()).collect()
    }
    let (mut miner, _commands, _cancel) = worker();
    let mut inventory = Inventory::default();
    inventory.change_filter(Filter::Linked);
    miner.apply(&mut inventory, update(Some("live"), Some(data.clone())));
    assert_eq!(ids(&inventory), ["live", "early", "sibling"]);

    inventory.selected = Some("early".into());
    miner.apply(&mut inventory, update(Some("sibling"), None));
    assert_eq!(ids(&inventory), ["sibling", "early", "live"]);
    assert_eq!(inventory.selected.as_deref(), Some("early"));
    inventory.change_filter(Filter::All);
    assert_eq!(ids(&inventory), ["early", "sibling", "live"]);
    inventory.change_filter(Filter::Linked);
    inventory.search("raiders");
    assert_eq!(ids(&inventory), ["early"]);
    inventory.search("");
    assert_eq!(ids(&inventory), ["sibling", "early", "live"]);

    miner.apply(&mut inventory, update(None, None));
    assert_eq!(ids(&inventory), ["early", "sibling", "live"]);
    miner.apply(&mut inventory, update(Some("live"), Some(data)));
    assert_eq!(ids(&inventory), ["live", "early", "sibling"]);
    miner.apply(&mut inventory, Event::Finished(Ok(())));
    assert_eq!(ids(&inventory), ["early", "sibling", "live"]);
}

async fn watching() -> Client {
    let twitch = Arc::new(Mutex::new(TwitchClient::new("".into(), Settings::load())));
    twitch.lock().await.settings.write().set_auto_claim(true);
    let now = Utc::now();
    let start = now - chrono::Duration::hours(1);
    let end = now + chrono::Duration::hours(2);
    let campaign = DropsCampaign::new(
        twitch.clone(),
        &json!({
            "id":"live","name":"Summer","status":"ACTIVE","startAt":start,"endAt":end,
            "self":{"isAccountConnected":true},"game":{"id":"42","displayName":"Example"},
            "timeBasedDrops":[{"id":"reward","name":"Cape","startAt":start,"endAt":end,
                "requiredMinutesWatched":30, "self":{"currentMinutesWatched":1},
                "benefitEdges":[{"benefit":{"name":"Cape","distributionType":"ENTITLEMENT"}}]}]
        }),
        Default::default(),
    )
    .unwrap();
    let channel = Channel::from_directory(
        twitch.clone(),
        &json!({
            "broadcaster":{"id":"7","login":"streamer"},
            "id":1,"game":{"id":"42","displayName":"Example"},"viewersCount":10
        }),
        true,
    )
    .unwrap();
    let mut client = twitch.lock().await;
    client.set_self_arc(twitch.clone()).await;
    client.channels.insert(7, Arc::new(Mutex::new(channel)));
    client.inventory.push(campaign);
    client.change_state(State::Restart);
    client.watch(7, false).await;
    drop(client);
    twitch
}

#[tokio::test]
async fn progress_and_corrections_reach_filtered_dashboard_without_refresh() {
    let twitch = watching().await;
    let changes = twitch.lock().await.subscribe_updates();
    let (mut miner, commands, _cancel) = worker();
    let (send, mut events) = mpsc::channel(4);
    let claims = twitch.lock().await.subscribe_claims();
    let observer = tokio::spawn({
        let twitch = twitch.clone();
        async move { observe(&twitch, commands, changes, claims, &send).await }
    });
    let mut inventory = Inventory::default();
    inventory.change_filter(Filter::Linked);
    inventory.search("cape");
    let progress = |id: &str, minutes: i32| json!({"type":"drop-progress","data":{"drop_id":id,"current_progress_min":minutes}});
    TwitchClient::process_drops(&twitch, 42, &progress("unknown", 10))
        .await
        .unwrap();
    let mut monitor = crate::monitor::Monitor::default();
    for minutes in [10, 8, 30] {
        TwitchClient::process_drops(&twitch, 42, &progress("reward", minutes))
            .await
            .unwrap();
        let event = timeout(LIMIT, events.recv()).await.unwrap().unwrap();
        monitor.record(&event);
        assert_eq!(monitor.entries.len(), 1);
        assert_eq!(
            monitor.entries[0].message,
            "Watching Example on streamer · Cape"
        );
        assert!(monitor.channels[0].watching);
        miner.apply(&mut inventory, event);
        let selected = inventory.visible().next().unwrap();
        assert!(inventory.is_selected(selected));
        assert_eq!(selected.drops[0].minutes, minutes);
        assert!(!selected.drops[0].claimed);
        let Miner::Active {
            current: Some(current),
            ..
        } = &miner
        else {
            panic!()
        };
        assert_eq!(current.channel, "streamer");
        assert_eq!(current.game, "Example");
        assert_eq!(current.campaign_id, "live");
        assert_eq!(current.reward.name, "Cape");
        assert_eq!(current.reward.minutes, minutes);
        assert_eq!(current.reward.required, 30);
    }
    monitor.record(&Event::Finished(Ok(())));
    assert!(monitor.channels.is_empty());
    assert_eq!(monitor.entries.len(), 2);
    assert_eq!(monitor.entries[0].message, "Mining stopped.");
    miner.stop();
    timeout(LIMIT, observer).await.unwrap().unwrap();
    release(&twitch).await;
    assert_eq!(Arc::strong_count(&twitch), 1);
}

#[tokio::test]
async fn refresh_reuses_mining_client_and_stop_blocks_late_updates() {
    let twitch = watching().await;
    let changes = twitch.lock().await.subscribe_updates();
    let (mut miner, commands, cancel) = worker();
    let (send, mut events) = mpsc::channel(4);
    let claims = twitch.lock().await.subscribe_claims();
    let observer = tokio::spawn({
        let twitch = twitch.clone();
        async move { observe(&twitch, commands, changes, claims, &send).await }
    });
    let mut inventory = Inventory::default();
    let Miner::Active { session, .. } = &miner else {
        panic!()
    };
    assert!(session.refresh());
    let event = timeout(LIMIT, events.recv()).await.unwrap().unwrap();
    miner.apply(&mut inventory, event);
    assert_eq!(twitch.lock().await.state(), State::InventoryFetch);
    assert!(inventory.loading);
    assert!(!miner.can_start(&inventory));
    twitch.lock().await.change_state(State::Idle);
    let late = timeout(LIMIT, events.recv()).await.unwrap().unwrap();
    miner.stop();
    assert!(cancel.await.is_err());
    assert!(!miner.can_start(&inventory));
    miner.apply(&mut inventory, late);
    assert!(matches!(miner, Miner::Stopping));
    miner.apply(&mut inventory, Event::Finished(Ok(())));
    assert!(miner.can_start(&inventory));
    assert_eq!(inventory.visible().count(), 1);
    timeout(LIMIT, observer).await.unwrap().unwrap();
    release(&twitch).await;
}

#[tokio::test]
async fn manual_collection_publishes_a_ready_reward_without_a_claim_notice() {
    let twitch = watching().await;
    let server = MockServer::start().await;
    let (mut changes, mut claims, mut revision) = {
        let mut client = twitch.lock().await;
        client.gql_endpoint = server.uri();
        client.settings.write().set_auto_claim(false);
        (
            client.subscribe_updates(),
            client.subscribe_claims(),
            Some(client.inventory_revision()),
        )
    };
    let event = json!({"type":"drop-claim","data":{
        "drop_id":"reward","drop_instance_id":"instance"
    }});
    timeout(LIMIT, TwitchClient::process_drops(&twitch, 42, &event))
        .await
        .unwrap()
        .unwrap();
    timeout(LIMIT, changes.changed()).await.unwrap().unwrap();
    {
        let client = twitch.lock().await;
        let update = Update::snapshot(&client, *changes.borrow_and_update(), &mut revision);
        assert!(update.current.is_none());
        let dashboard = update.inventory.unwrap();
        let reward = &dashboard.campaigns[0].drops[0];
        assert!(reward.claimable && !reward.claimed);
        assert!(dashboard.history.is_empty());
        assert_eq!(reward.minutes, reward.required);
    }
    assert!(server.received_requests().await.unwrap().is_empty());
    assert!(claims.try_recv().is_err());
    release(&twitch).await;
}

#[tokio::test]
async fn confirmed_claim_reaches_view_before_next_drop_check() {
    let twitch = watching().await;
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
            "data":{"claimDropRewards":{"status":"ELIGIBLE_FOR_ALL"}}
        }])))
        .expect(1)
        .mount(&server)
        .await;
    twitch.lock().await.gql_endpoint = server.uri();
    let mut changes = twitch.lock().await.subscribe_updates();
    let claim = tokio::spawn({
        let twitch = twitch.clone();
        async move {
            TwitchClient::process_drops(&twitch,42,&json!({
            "type":"drop-claim","data":{"drop_id":"reward","drop_instance_id":"test-instance"}
        })).await.unwrap()
        }
    });
    timeout(LIMIT, async {
        loop {
            changes.changed().await.unwrap();
            let client = twitch.lock().await;
            let snapshot = Update::snapshot(&client, *changes.borrow_and_update(), &mut None);
            let dashboard = snapshot.inventory.unwrap();
            let reward = &dashboard.campaigns[0].drops[0];
            if reward.claimed {
                assert!(!reward.claimable);
                assert_eq!(dashboard.history.len(), 1);
                let claim = &dashboard.history[0];
                assert_eq!(claim.game.as_deref(), Some("Example"));
                assert_eq!(claim.reward, "Cape");
                assert!(claim.at.is_some());
                assert_eq!(reward.minutes, 30);
                break;
            }
        }
    })
    .await
    .unwrap();
    claim.abort();
    let _ = claim.await;
    release(&twitch).await;
    assert_eq!(Arc::strong_count(&twitch), 1);
}

#[tokio::test]
async fn stop_before_authentication_does_not_start_the_miner() {
    let (mut miner, commands, cancel) = worker();
    miner.stop();
    let (send, mut events) = mpsc::channel(1);
    timeout(LIMIT, run(Settings::load(), commands, cancel, &send))
        .await
        .unwrap()
        .unwrap();
    assert!(events.try_recv().is_err());
}

#[tokio::test]
async fn state_changes_do_not_redate_inventory_or_replace_the_filtered_list() {
    let twitch = watching().await;
    let changes = twitch.lock().await.subscribe_updates();
    let (mut miner, commands, _cancel) = worker();
    let (send, mut events) = mpsc::channel(4);
    let claims = twitch.lock().await.subscribe_claims();
    let observer = tokio::spawn({
        let twitch = twitch.clone();
        async move { observe(&twitch, commands, changes, claims, &send).await }
    });
    twitch.lock().await.change_state(State::Restart);
    let mut inventory = Inventory::default();
    miner.apply(
        &mut inventory,
        timeout(LIMIT, events.recv()).await.unwrap().unwrap(),
    );
    let mut earlier = inventory.snapshot().unwrap().clone();
    earlier.updated_at = "earlier".into();
    inventory.finish(Ok(earlier));
    twitch.lock().await.change_state(State::InventoryFetch);
    miner.apply(
        &mut inventory,
        timeout(LIMIT, events.recv()).await.unwrap().unwrap(),
    );
    assert_eq!(inventory.snapshot().unwrap().updated_at, "earlier");
    assert!(inventory.loading);
    miner.stop();
    timeout(LIMIT, observer).await.unwrap().unwrap();
    release(&twitch).await;
}

#[tokio::test]
async fn priority_only_requires_a_linked_ranked_game_independent_of_search() {
    let client = watching().await;
    let mut inventory = Inventory::default();
    inventory.finish(Ok(Dashboard::from_client(
        &*client.lock().await,
        Utc::now(),
    )));
    let fresh = || {
        let mut settings = Settings::load();
        settings.set_priority_mode(PriorityMode::PriorityOnly);
        settings.set_priority(Vec::new());
        settings.set_exclude(Default::default());
        settings
    };
    assert!(session_settings(fresh(), &inventory).is_err());
    let mut excluded = fresh();
    excluded.set_priority(vec!["Example".into()]);
    excluded.set_exclude(["Example".to_string()].into());
    assert!(session_settings(excluded, &inventory).is_err());
    let mut configured = fresh();
    configured.set_priority(vec!["Saved game".into()]);
    assert!(session_settings(configured.clone(), &inventory).is_err());
    inventory.search("nonexistent");
    configured.add_to_priority("Example".into());
    assert!(session_settings(configured, &inventory).is_ok());
    let mut automatic = fresh();
    automatic.set_priority_mode(PriorityMode::EndingSoonest);
    assert!(session_settings(automatic.clone(), &inventory)
        .unwrap()
        .priority()
        .is_empty());
    inventory.finish(Ok(Dashboard {
        campaigns: Vec::new(),
        history: Default::default(),
        updated_at: String::new(),
    }));
    assert!(session_settings(automatic, &inventory).is_err());
    release(&client).await;
}

#[tokio::test]
async fn mode_menu_keeps_the_active_session_when_no_ranked_game_is_available() {
    let twitch = watching().await;
    let mut inventory = Inventory::default();
    inventory.finish(Ok(Dashboard::from_client(
        &*twitch.lock().await,
        Utc::now(),
    )));
    let (miner, mut commands, _cancel) = worker();
    let mut settings = Settings::load();
    settings.set_priority_mode(PriorityMode::EndingSoonest);
    settings.set_priority(vec!["Unlinked".into()]);
    settings.set_exclude(Default::default());
    assert!(miner
        .change_mode(&mut settings, &inventory, PriorityMode::PriorityOnly)
        .is_err());
    assert_eq!(settings.priority_mode(), PriorityMode::EndingSoonest);
    assert_eq!(settings.priority(), ["Unlinked"]);
    assert!(commands.try_recv().is_err());
    release(&twitch).await;
}

#[test]
fn mode_menu_skips_reselection_and_preserves_settings_when_the_worker_is_busy() {
    let (miner, mut commands, _cancel) = worker();
    let inventory = Inventory::default();
    let mut settings = Settings::load();
    settings.set_priority_mode(PriorityMode::EndingSoonest);
    let Miner::Active { session, .. } = &miner else {
        unreachable!()
    };
    assert!(session.refresh());
    miner
        .change_mode(&mut settings, &inventory, PriorityMode::EndingSoonest)
        .unwrap();
    assert!(miner
        .change_mode(&mut settings, &inventory, PriorityMode::LowAvblFirst)
        .is_err());
    assert_eq!(settings.priority_mode(), PriorityMode::EndingSoonest);
    assert!(matches!(commands.try_recv(), Ok(Command::Refresh)));
    assert!(commands.try_recv().is_err());
}

#[tokio::test]
async fn priority_only_settings_reject_an_empty_ranked_queue_before_saving() {
    let twitch = watching().await;
    let mut inventory = Inventory::default();
    inventory.finish(Ok(Dashboard::from_client(
        &*twitch.lock().await,
        Utc::now(),
    )));
    let (miner, mut commands, _cancel) = worker();
    // Fill the queue to verify validation precedes worker reservation and disk I/O.
    let Miner::Active { session, .. } = &miner else {
        unreachable!()
    };
    assert!(session.refresh());
    let mut current = Settings::load();
    current.set_priority_mode(PriorityMode::EndingSoonest);
    current.set_priority(Vec::new());
    current.set_exclude(Default::default());
    let mut draft = current.clone();
    draft.set_priority_mode(PriorityMode::PriorityOnly);
    let expected = priorities::validate(&draft, &inventory).unwrap_err();
    assert_eq!(
        miner.save_settings(&current, &mut draft, &inventory),
        Err(expected)
    );
    assert_eq!(current.priority_mode(), PriorityMode::EndingSoonest);

    current.set_priority_mode(PriorityMode::PriorityOnly);
    current.add_to_priority("Example".into());
    assert_eq!(
        miner.save_settings(&current, &mut draft, &inventory),
        Err(expected)
    );
    let mut excluded = current.clone();
    excluded.set_exclude(["Example".to_owned()].into());
    let expected = priorities::validate(&excluded, &inventory).unwrap_err();
    assert_eq!(
        miner.save_settings(&current, &mut excluded, &inventory),
        Err(expected)
    );
    assert!(matches!(commands.try_recv(), Ok(Command::Refresh)));
    assert!(commands.try_recv().is_err());
    release(&twitch).await;
}

#[tokio::test]
async fn applying_priorities_reselects_the_stream_and_clears_the_previous_title() {
    let twitch = watching().await;
    let changes = twitch.lock().await.subscribe_updates();
    let (mut miner, commands, _cancel) = worker();
    let (send, mut events) = mpsc::channel(4);
    let claims = twitch.lock().await.subscribe_claims();
    let observer = tokio::spawn({
        let twitch = twitch.clone();
        async move { observe(&twitch, commands, changes, claims, &send).await }
    });
    let mut inventory = Inventory::default();
    inventory.change_filter(Filter::Expired);
    twitch.lock().await.change_state(State::Restart);
    miner.apply(
        &mut inventory,
        timeout(LIMIT, events.recv()).await.unwrap().unwrap(),
    );
    assert!(inventory.selected.is_none());
    let Miner::Active {
        session,
        current: Some(now),
        ..
    } = &miner
    else {
        panic!()
    };
    assert_eq!(now.game, "Example");
    let mut draft = Settings::load();
    draft.set_priority_mode(PriorityMode::PriorityOnly);
    draft.set_priority(vec!["Another game".into()]);
    session
        .commands
        .try_send(Command::Apply(Box::new(draft)))
        .unwrap();
    miner.apply(
        &mut inventory,
        timeout(LIMIT, events.recv()).await.unwrap().unwrap(),
    );
    assert!(matches!(miner, Miner::Active { current: None, .. }));
    {
        let c = twitch.lock().await;
        assert_eq!(c.state(), State::GamesUpdate);
        assert_eq!(
            c.settings.read().priority_mode(),
            PriorityMode::PriorityOnly
        );
        assert_eq!(c.settings.read().priority(), ["Another game"]);
    }
    miner.stop();
    timeout(LIMIT, observer).await.unwrap().unwrap();
    release(&twitch).await;
}

#[tokio::test]
async fn now_mining_prefers_progress_on_the_watched_channel_over_another_shorter_reward() {
    let twitch = watching().await;
    {
        let mut c = twitch.lock().await;
        let mut short = c.inventory[0].timed_drops["reward"].clone();
        short.base.id = "short".into();
        short.required_minutes = 10;
        c.inventory[0].timed_drops.insert("short".into(), short);
        assert_eq!(super::watching(&c).unwrap().reward.id, "short");
    }
    TwitchClient::process_drops(
        &twitch,
        42,
        &json!({
            "type":"drop-progress","data":{"drop_id":"reward","current_progress_min":5}
        }),
    )
    .await
    .unwrap();
    {
        let c = twitch.lock().await;
        let now = super::watching(&c).unwrap();
        assert_eq!(now.reward.id, "reward");
        assert_eq!(now.reward.minutes, 5);
        c.stop_watching();
        assert!(super::watching(&c).is_none());
    }
    release(&twitch).await;
}

#[tokio::test]
async fn inventory_marks_estimated_minutes_until_twitch_confirms_them() {
    let twitch = watching().await;
    {
        let mut c = twitch.lock().await;
        c.inventory[0]
            .timed_drops
            .get_mut("reward")
            .unwrap()
            .add_minutes(1);
        let data = Dashboard::from_client(&c, Utc::now());
        assert_eq!(data.campaigns[0].drops[0].watch_time(), "~2 / 30 min");
    }
    TwitchClient::process_drops(
        &twitch,
        42,
        &json!({
            "type":"drop-progress","data":{"drop_id":"reward","current_progress_min":2}
        }),
    )
    .await
    .unwrap();
    let data = Dashboard::from_client(&*twitch.lock().await, Utc::now());
    assert_eq!(data.campaigns[0].drops[0].watch_time(), "2 / 30 min");
    release(&twitch).await;
}

#[tokio::test]
async fn repeated_close_waits_for_worker_completion_even_if_stop_is_underway() {
    let (mut miner, _commands, cancel) = worker();
    assert!(!miner.request_close());
    assert!(cancel.await.is_err());
    assert!(!miner.request_close());
    let mut inventory = Inventory::default();
    miner.apply(&mut inventory, Event::Connection(true));
    assert!(!miner.request_close());
    miner.apply(&mut inventory, Event::Finished(Ok(())));
    assert!(miner.request_close());
    assert!(Miner::Failed("offline").request_close());
}

#[tokio::test]
async fn shutdown_finishes_delayed_channel_checks_before_releasing_the_worker() {
    let twitch = watching().await;
    let check = {
        let channel = twitch.lock().await.channels[&7].clone();
        let mut channel = channel.lock().await;
        channel.check_online(&twitch);
        channel.pending_stream_up.as_ref().unwrap().abort_handle()
    };
    assert!(!check.is_finished());

    timeout(LIMIT, release(&twitch)).await.unwrap();

    assert!(check.is_finished());
    assert_eq!(*twitch.lock().await.watching_channel.read(), None);
    assert_eq!(Arc::strong_count(&twitch), 1);
}

#[test]
fn worker_failure_is_reported_after_join() {
    let worker = Worker(std::thread::spawn(|| panic!("worker failed")));
    assert!(matches!(worker.finish(), Event::Finished(Err(_))));
}

#[tokio::test]
async fn changing_mining_settings_rebuilds_discovery_and_http_session() {
    let twitch = watching().await;
    let changes = twitch.lock().await.subscribe_updates();
    let (mut miner, commands, _cancel) = worker();
    let (send, mut events) = mpsc::channel(4);
    let claims = twitch.lock().await.subscribe_claims();
    let observer = tokio::spawn({
        let twitch = twitch.clone();
        async move { observe(&twitch, commands, changes, claims, &send).await }
    });
    let mut draft = Settings::load();
    draft.set_exclude(["Example".to_string()].into());
    draft.set_available_drops_check(true);
    draft.set_enable_badges_emotes(true);
    draft.set_auto_claim(false);
    draft.set_proxy(Some("http://127.0.0.1:9999".into()));
    twitch.lock().await.session = Some(reqwest::Client::new());
    let Miner::Active { session, .. } = &miner else {
        panic!()
    };
    session
        .commands
        .try_send(Command::Apply(Box::new(draft)))
        .unwrap();
    timeout(LIMIT, events.recv()).await.unwrap().unwrap();
    {
        let client = twitch.lock().await;
        assert!(client.session.is_none());
        assert_eq!(client.state(), State::GamesUpdate);
        let settings = client.settings.read();
        assert!(settings.is_excluded("Example"));
        assert!(settings.available_drops_check());
        assert!(settings.enable_badges_emotes());
        assert!(!settings.auto_claim());
    }
    miner.stop();
    timeout(LIMIT, observer).await.unwrap().unwrap();
    release(&twitch).await;
}

#[test]
fn changing_only_auto_claim_reaches_the_active_worker() {
    let (miner, mut commands, _cancel) = worker();
    let mut draft = Settings::load();
    let mut current = draft.clone();
    current.set_auto_claim(!draft.auto_claim());
    miner
        .save_settings(&current, &mut draft, &Inventory::default())
        .unwrap();
    assert!(matches!(
        commands.try_recv(),
        Ok(Command::Apply(settings)) if settings.auto_claim() == draft.auto_claim()
    ));
}

#[test]
fn desktop_preferences_do_not_interrupt_mining() {
    let (miner, mut commands, _cancel) = worker();
    let mut current = Settings::load();
    let mut draft = current.clone();
    current.set_tray_notifications(!draft.tray_notifications());
    current.set_background_mining(!draft.background_mining());
    current.set_check_for_updates(!draft.check_for_updates());
    miner
        .save_settings(&current, &mut draft, &Inventory::default())
        .unwrap();
    assert!(commands.try_recv().is_err());
}

#[tokio::test]
async fn one_notice_for_a_confirmed_claim_despite_repeated_events() {
    let twitch = watching().await;
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
            "data":{"claimDropRewards":{"status":"ELIGIBLE_FOR_ALL"}}
        }])))
        .expect(1)
        .mount(&server)
        .await;
    let (changes, claims) = {
        let mut c = twitch.lock().await;
        c.gql_endpoint = server.uri();
        c.stop_watching();
        (c.subscribe_updates(), c.subscribe_claims())
    };
    let (mut miner, commands, _cancel) = worker();
    let (send, mut events) = mpsc::channel(16);
    let observer = tokio::spawn({
        let twitch = twitch.clone();
        async move { observe(&twitch, commands, changes, claims, &send).await }
    });
    let message =
        json!({"type":"drop-claim","data":{"drop_id":"reward","drop_instance_id":"instance"}});
    let handler = TwitchClient::process_drops(&twitch, 42, &message);
    tokio::pin!(handler);
    let notice = async {
        loop {
            if let Event::Claimed(claim) = events.recv().await.unwrap() {
                break claim;
            }
        }
    };
    let claim = tokio::select! {
        result = &mut handler => panic!("handler ended before notice: {result:?}"),
        claim = timeout(LIMIT, notice) => claim.unwrap(),
    };
    // Keep the mock request on real time, skipping only the publication delay.
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(4)).await;
    tokio::time::resume();
    timeout(LIMIT, handler).await.unwrap().unwrap();
    timeout(LIMIT, TwitchClient::process_drops(&twitch, 42, &message))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(claim.game, "Example");
    assert_eq!(claim.reward, "Cape");
    assert_eq!((claim.claimed, claim.total), (1, 1));
    miner.stop();
    timeout(LIMIT, observer).await.unwrap().unwrap();
    while let Some(event) = events.recv().await {
        assert!(!matches!(event, Event::Claimed(_)));
    }
    release(&twitch).await;
}

#[tokio::test]
async fn channel_list_tracks_eligibility_and_dispatches_switches_through_the_worker() {
    let twitch = watching().await;
    let other = Channel::from_directory(
        twitch.clone(),
        &json!({
            "broadcaster":{"id":"8","login":"other"},
            "id":2,"game":{"id":"42","displayName":"Example"},"viewersCount":300
        }),
        true,
    )
    .unwrap();
    let other = Arc::new(Mutex::new(other));
    let (changes, claims) = {
        let mut c = twitch.lock().await;
        c.channels.insert(8, other.clone());
        c.wanted_games = vec![c.inventory[0].game.clone()];
        let rows = channel_rows(&c);
        assert_eq!(rows.len(), 2);
        assert!(rows[0].watching && !rows[0].eligible);
        assert_eq!(rows[1].name, "other");
        assert_eq!(rows[1].viewers, Some(300));
        assert!(rows[1].eligible);
        c.inventory[0].linked = false;
        assert!(!channel_rows(&c)[1].eligible);
        assert!(!c.request_channel(8));
        c.inventory[0].linked = true;
        let guard = other.try_lock().unwrap();
        assert!(!channel_rows(&c)[1].eligible);
        guard.stream.as_ref().unwrap().write().drops_enabled = false;
        drop(guard);
        assert!(!channel_rows(&c)[1].eligible);
        other
            .try_lock()
            .unwrap()
            .stream
            .as_ref()
            .unwrap()
            .write()
            .drops_enabled = true;
        (c.subscribe_updates(), c.subscribe_claims())
    };
    let (miner, commands, _cancel) = worker();
    let Miner::Active { session, .. } = miner else {
        panic!()
    };
    let (tx, mut rx) = mpsc::channel(4);
    let observer = tokio::spawn({
        let twitch = twitch.clone();
        async move { observe(&twitch, commands, changes, claims, &tx).await }
    });
    assert!(session.switch(7));
    assert!(matches!(
        timeout(LIMIT, rx.recv()).await.unwrap(),
        Some(Event::SwitchRejected)
    ));
    assert!(session.switch(8));
    let Some(Event::Changed(update)) = timeout(LIMIT, rx.recv()).await.unwrap() else {
        panic!()
    };
    assert!(update.channels.iter().all(|row| !row.eligible));
    assert_eq!(twitch.lock().await.state(), State::ChannelSwitch);
    drop(session);
    timeout(LIMIT, observer).await.unwrap().unwrap();
    release(&twitch).await;
}

#[tokio::test]
async fn mining_refresh_keeps_unlinked_campaigns_browsable_but_out_of_claims_and_priorities() {
    let server = MockServer::start().await;
    let now = Utc::now();
    let start = now - chrono::Duration::hours(1);
    let end = now + chrono::Duration::hours(2);
    let campaign = |id: &str, linked: bool| {
        json!({
            "id":id, "name":id, "status":"ACTIVE", "startAt":start,"endAt":end,
            "game":{"id":id,"displayName":format!("Game {id}")},
            "self":{"isAccountConnected":linked},"allow":{"channels":null},
            "timeBasedDrops":[{"id":id,"startAt":start,"endAt":end,"requiredMinutesWatched":30,
                "benefitEdges":[{"benefit":{"name":"Cape","distributionType":"ENTITLEMENT"}}]}]
        })
    };
    let linked = campaign("1", true);
    let unlinked = campaign("2", false);
    let mut expired = campaign("3", false);
    expired["status"] = json!("EXPIRED");
    expired["timeBasedDrops"][0]["self"] = json!({"isClaimed":true});
    let ongoing = json!({"dropCampaignsInProgress":[linked],"gameEventDrops":[]});
    let available = json!([{"id":"2","status":"ACTIVE"}, expired]);
    Mock::given(method("POST"))
        .respond_with(move |req: &wiremock::Request| {
            let body = req.body_json::<serde_json::Value>().unwrap();
            let data = match body[0]["operationName"].as_str() {
                Some("Inventory") => json!({"currentUser":{"inventory":ongoing}}),
                Some("ViewerDropsDashboard") => json!({"currentUser":{"dropCampaigns":available}}),
                Some("DropCampaignDetails") => json!({"user":{"dropCampaign":unlinked}}),
                _ => return ResponseTemplate::new(400),
            };
            ResponseTemplate::new(200).set_body_json(json!([{"data":data}]))
        })
        .expect(3)
        .mount(&server)
        .await;
    let mut settings = Settings::load();
    settings.set_exclude(Default::default());
    settings.set_priority(Vec::new());
    let mut client = TwitchClient::new("unused".into(), settings.clone()).linked_only();
    client.auth_state.write().user_id = Some(42);
    client.gql_endpoint = server.uri();
    let twitch = Arc::new(Mutex::new(client));
    twitch.lock().await.set_self_arc(twitch.clone()).await;
    TwitchClient::refresh_inventory(&twitch).await.unwrap();
    let mut inventory = Inventory::default();
    {
        let client = twitch.lock().await;
        assert_eq!(client.inventory.len(), 1);
        assert!(!client.campaigns.contains_key("2"));
        assert!(!client.drops.contains_key("2"));
        assert!(!client.drops.contains_key("3"));
        let update = Update::snapshot(&client, InventoryStatus::Ready, &mut None);
        inventory.finish(Ok(update.inventory.unwrap()));
    }
    assert_eq!(inventory.visible().count(), 2);
    assert_eq!(priorities::games(&settings, &inventory), ["Game 1"]);
    for filter in [Filter::Expired, Filter::Completed] {
        inventory.change_filter(filter);
        assert_eq!(inventory.visible().len(), 1);
        assert_eq!(inventory.selected.as_deref(), Some("3"));
    }
    inventory.change_filter(Filter::All);
    inventory.search("Game 2");
    assert_eq!(inventory.selected.as_deref(), Some("2"));
    let event = json!({"type":"drop-claim","data":{"drop_id":"2","drop_instance_id":"fixture"}});
    TwitchClient::process_drops(&twitch, 42, &event)
        .await
        .unwrap();
    inventory.change_filter(Filter::Linked);
    assert!(inventory.selected.is_none());
    release(&twitch).await;
    assert_eq!(Arc::strong_count(&twitch), 1);
}
