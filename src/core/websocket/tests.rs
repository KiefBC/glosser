use super::*;
use crate::core::twitch::TwitchClient;
use crate::settings::Settings;
use serde_json::{json, Value};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;
use tokio::time::timeout;
use tokio_tungstenite::{accept_async, tungstenite::Message};

const LIMIT: Duration = Duration::from_secs(3);
type Peer = WebSocketStream<TcpStream>;

fn drops() -> WebsocketTopic {
    WebsocketTopic::User {
        topic_type: "Drops".into(),
        user_id: 42,
    }
}

fn channel(id: i64) -> WebsocketTopic {
    WebsocketTopic::Channel {
        topic_type: "StreamState".into(),
        channel_id: id,
    }
}

async fn fixture() -> (
    TcpListener,
    Arc<Mutex<TwitchClient>>,
    Arc<Mutex<WebsocketPool>>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client = TwitchClient::new("unused".into(), Settings::load());
    client.settings.write().set_auto_claim(true);
    client.auth_state.write().access_token = Some("test-token".into());
    client.auth_state.write().user_id = Some(42);
    let pool = client.websocket.clone();
    let twitch = Arc::new(Mutex::new(client));
    {
        let mut pool = pool.lock().await;
        pool.set_twitch_client(twitch.clone());
        pool.endpoint = format!("ws://{}", listener.local_addr().unwrap());
    }
    (listener, twitch, pool)
}

async fn receive(peer: &mut Peer) -> Value {
    let msg = timeout(LIMIT, peer.next()).await.unwrap().unwrap().unwrap();
    serde_json::from_str(msg.to_text().unwrap()).unwrap()
}

async fn send(peer: &mut Peer, value: Value) {
    peer.send(Message::Text(value.to_string())).await.unwrap();
}

async fn accept(listener: &TcpListener) -> Peer {
    let (tcp, _) = timeout(LIMIT, listener.accept())
        .await
        .expect("no websocket connection")
        .unwrap();
    let mut peer = timeout(LIMIT, accept_async(tcp)).await.unwrap().unwrap();
    assert_eq!(receive(&mut peer).await, json!({"type":"PING"}));
    peer
}

async fn subscription(peer: &mut Peer, action: &str) -> HashSet<String> {
    let frame = receive(peer).await;
    assert_eq!(frame["type"], action);
    assert_eq!(frame["nonce"].as_str().unwrap().len(), 30);
    assert_eq!(frame["data"]["auth_token"], "test-token");
    let topics = frame["data"]["topics"].as_array().unwrap();
    assert!((1..=20).contains(&topics.len()));
    topics
        .iter()
        .map(|t| t.as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn secure_connection_starts_tls_handshake() {
    use tokio::io::AsyncReadExt;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("wss://{}/v1", listener.local_addr().unwrap());
    let probe = async {
        let (mut tcp, _) = listener.accept().await.unwrap();
        tcp.read_u8().await
    };
    let (byte, _) = timeout(LIMIT, async { tokio::join!(probe, connect_async(url)) })
        .await
        .unwrap();
    assert_eq!(byte.unwrap(), 0x16);
}

#[test]
fn topic_keys_match_pubsub() {
    assert_eq!(drops().to_string(), "user-drop-events.42");
    assert_eq!(channel(7).to_string(), "video-playback-by-id.7");
    assert_eq!(
        WebsocketTopic::User {
            topic_type: "Notifications".into(),
            user_id: 42
        }
        .to_string(),
        "onsite-notifications.42"
    );
    assert_eq!(
        WebsocketTopic::Channel {
            topic_type: "StreamUpdate".into(),
            channel_id: 7
        }
        .to_string(),
        "broadcast-settings-update.7"
    );
}

#[tokio::test]
async fn pool_deduplicates_across_full_sockets_and_recycles_capacity() {
    let mut pool = WebsocketPool::new();
    let topics: HashSet<_> = (0..51).map(channel).collect();
    pool.add_topics(topics.clone()).unwrap();
    pool.add_topics(topics).unwrap();
    assert_eq!(
        pool.websockets
            .iter()
            .map(|ws| ws.topics.len())
            .sum::<usize>(),
        51
    );
    let removed = pool.websockets[0].topics.keys().next().unwrap().clone();
    pool.remove_topics(HashSet::from([removed])).await.unwrap();
    assert_eq!(pool.websockets.len(), 1);
    assert_eq!(pool.websockets[0].topics.len(), 50);
    pool.remove_topics(pool.websockets[0].topics.keys().cloned().collect())
        .await
        .unwrap();
    assert!(pool.websockets.is_empty());
}

#[tokio::test]
async fn running_pool_starts_late_sockets_and_sends_authenticated_deltas() {
    let (listener, twitch, pool) = fixture().await;
    let _busy = twitch.lock().await;
    let mut pool = pool.lock().await;
    pool.start().await.unwrap();
    assert!(pool.is_running());
    pool.add_topics(HashSet::from([drops()])).unwrap();
    let mut peer = accept(&listener).await;
    assert!(pool.websockets[0].is_connected());
    let mut drops_connection = pool.drops_connection().unwrap();
    assert!(*drops_connection.borrow_and_update());
    assert_eq!(
        subscription(&mut peer, "LISTEN").await,
        HashSet::from(["user-drop-events.42".into()])
    );
    pool.add_topics((0..21).map(channel).collect()).unwrap();
    let mut topics = subscription(&mut peer, "LISTEN").await;
    topics.extend(subscription(&mut peer, "LISTEN").await);
    assert_eq!(
        topics,
        (0..21)
            .map(|id| format!("video-playback-by-id.{id}"))
            .collect()
    );
    pool.remove_topics(HashSet::from([channel(7).to_string()]))
        .await
        .unwrap();
    assert_eq!(
        subscription(&mut peer, "UNLISTEN").await,
        HashSet::from(["video-playback-by-id.7".into()])
    );
    pool.stop(false).await.unwrap();
    assert!(!pool.is_running());
    assert!(!pool.websockets[0].is_connected());
    assert!(!*drops_connection.borrow_and_update());
    assert!(pool.drops_connection().is_none());
}

#[tokio::test]
async fn preloaded_pool_can_connect_and_restart() {
    let (listener, _twitch, pool) = fixture().await;
    let mut pool = pool.lock().await;
    pool.add_topics(HashSet::from([drops()])).unwrap();
    for _ in 0..2 {
        let (result, mut peer) = tokio::join!(pool.start(), accept(&listener));
        result.unwrap();
        assert_eq!(
            subscription(&mut peer, "LISTEN").await,
            HashSet::from([drops().to_string()])
        );
        pool.stop(false).await.unwrap();
        assert!(matches!(
            timeout(LIMIT, peer.next()).await.unwrap(),
            Some(Ok(Message::Close(_)))
        ));
    }
}

async fn event(peer: &mut Peer, topic: &str, payload: Value) {
    send(
        peer,
        json!({"type":"MESSAGE","data":{"topic":topic,"message":payload.to_string()}}),
    )
    .await;
}

#[tokio::test]
async fn reconnect_resubscribes_while_drop_handler_waits_for_client() {
    let (listener, twitch, pool) = fixture().await;
    crate::core::twitch::drop_tests::watching(&twitch).await;
    let client = twitch.lock().await;
    let progress = client.drop_progress.clone();
    let mut updates = client.subscribe_updates();
    let mut pool = pool.lock().await;
    pool.start().await.unwrap();
    pool.add_topics(HashSet::from([drops()])).unwrap();
    let mut peer = accept(&listener).await;
    subscription(&mut peer, "LISTEN").await;
    for (topic, id) in [
        ("user-drop-events.999", "other"),
        ("user-drop-events.42", "expected"),
    ] {
        let progress = json!({
            "type": "drop-progress",
            "data": {"drop_id": id, "current_progress_min": 4, "required_progress_min": 15}
        });
        event(&mut peer, topic, progress).await;
    }
    client.auth_state.write().access_token = Some("refreshed".into());
    send(&mut peer, json!({"type":"RECONNECT"})).await;
    let mut second = accept(&listener).await;
    let frame = receive(&mut second).await;
    assert_eq!(frame["type"], "LISTEN");
    assert_eq!(frame["data"]["topics"], json!(["user-drop-events.42"]));
    assert_eq!(frame["data"]["auth_token"], "refreshed");
    drop(client);
    timeout(LIMIT, updates.changed()).await.unwrap().unwrap();
    assert_eq!(progress.read()["expected"].current_minutes, 4);
    assert_eq!(progress.read().len(), 1);
    assert_eq!(
        twitch.lock().await.drops["expected"].real_current_minutes,
        4
    );
    pool.stop(true).await.unwrap();
}

#[tokio::test]
async fn pong_keeps_connection_and_missing_next_pong_reconnects() {
    let (listener, _twitch, pool) = fixture().await;
    let mut pool = pool.lock().await;
    pool.start().await.unwrap();
    pool.add_topics(HashSet::from([drops()])).unwrap();
    let mut peer = accept(&listener).await;
    subscription(&mut peer, "LISTEN").await;
    send(&mut peer, json!({"type":"PONG"})).await;
    peer.send(Message::Ping(Vec::new())).await.unwrap();
    assert_eq!(
        timeout(LIMIT, peer.next()).await.unwrap().unwrap().unwrap(),
        Message::Pong(Vec::new())
    );
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(PING_TIMEOUT_SECONDS + 1)).await;
    tokio::time::resume();
    pool.add_topics(HashSet::from([channel(1)])).unwrap();
    subscription(&mut peer, "LISTEN").await;
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(PING_INTERVAL_MINUTES * 60)).await;
    tokio::time::resume();
    assert_eq!(receive(&mut peer).await, json!({"type":"PING"}));
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(PING_TIMEOUT_SECONDS + 1)).await;
    tokio::time::resume();
    let mut second = accept(&listener).await;
    assert_eq!(subscription(&mut second, "LISTEN").await.len(), 2);
    pool.stop(true).await.unwrap();
}

#[tokio::test]
async fn channel_events_route_by_exact_wire_topic_and_ignore_removed_subscriptions() {
    use crate::core::channel::{Channel, Stream};
    let (listener, twitch, pool) = fixture().await;
    let mut ch = Channel::new(twitch.clone(), 7, "test".into(), None, false);
    ch.set_stream(Stream::new(
        Arc::new(RwLock::new(ch.clone())),
        1,
        None,
        1,
        "test".into(),
        true,
    ));
    let ch = Arc::new(Mutex::new(ch));
    twitch.lock().await.channels.insert(7, ch.clone());
    let mut pool = pool.lock().await;
    pool.start().await.unwrap();
    pool.add_topics(HashSet::from([
        channel(7),
        WebsocketTopic::Channel {
            topic_type: "StreamUpdate".into(),
            channel_id: 7,
        },
    ]))
    .unwrap();
    let mut peer = accept(&listener).await;
    subscription(&mut peer, "LISTEN").await;
    send(
        &mut peer,
        json!({"type":"MESSAGE","data":{"topic":"video-playback-by-id.7","message":"{"}}),
    )
    .await;
    event(
        &mut peer,
        "video-playback-by-id.7",
        json!({"type":"viewcount","viewers":87}),
    )
    .await;
    timeout(LIMIT, async {
        while ch.lock().await.viewers() != Some(87) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    pool.remove_topics(HashSet::from([channel(7).to_string()]))
        .await
        .unwrap();
    subscription(&mut peer, "UNLISTEN").await;
    event(
        &mut peer,
        "video-playback-by-id.7",
        json!({"type":"viewcount","viewers":101}),
    )
    .await;
    event(
        &mut peer,
        "broadcast-settings-update.7",
        json!({"type":"broadcast_settings_update"}),
    )
    .await;
    timeout(LIMIT, async {
        while ch.lock().await.pending_stream_up.is_none() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    ch.lock().await.cancel_pending_stream_up();
    assert_eq!(ch.lock().await.viewers(), Some(87));
    pool.stop(true).await.unwrap();
}

#[tokio::test]
async fn reward_notifications_refresh_inventory_and_acknowledge_only_rewards() {
    use wiremock::{matchers::method, Mock, MockServer, ResponseTemplate};
    let (listener, twitch, pool) = fixture().await;
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{"data":{}}])))
        .expect(2)
        .mount(&server)
        .await;
    twitch.lock().await.gql_endpoint = server.uri();
    let mut pool = pool.lock().await;
    pool.start().await.unwrap();
    pool.add_topics(HashSet::from([WebsocketTopic::User {
        topic_type: "Notifications".into(),
        user_id: 42,
    }]))
    .unwrap();
    let mut peer = accept(&listener).await;
    subscription(&mut peer, "LISTEN").await;
    for kind in [
        "irrelevant",
        "user_drop_reward_reminder_notification",
        "quests_viewer_reward_campaign_earned_emote",
    ] {
        event(
            &mut peer,
            "onsite-notifications.42",
            json!({"type":"create-notification","data":{"notification":{"type":kind,"id":kind}}}),
        )
        .await;
    }
    let requests = timeout(LIMIT, async {
        loop {
            let requests = server.received_requests().await.unwrap();
            if requests.len() >= 2 {
                break requests;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        twitch.lock().await.state(),
        crate::constants::State::InventoryFetch
    );
    let ids: HashSet<_> = requests
        .iter()
        .map(|req| {
            let op = &req.body_json::<Value>().unwrap()[0];
            assert_eq!(
                op["operationName"],
                "OnsiteNotifications_DeleteNotification"
            );
            op["variables"]["input"]["id"].as_str().unwrap().to_owned()
        })
        .collect();
    assert_eq!(
        ids,
        HashSet::from([
            "user_drop_reward_reminder_notification".into(),
            "quests_viewer_reward_campaign_earned_emote".into()
        ])
    );
    pool.stop(true).await.unwrap();
}

#[tokio::test]
async fn run_stops_pool_on_exit() {
    let (_listener, twitch, pool) = fixture().await;
    {
        let client = twitch.lock().await;
        client.auth_state.write().device_id = Some("test".into());
        client.close();
    }
    timeout(LIMIT, TwitchClient::run(&twitch))
        .await
        .unwrap()
        .unwrap();
    let pool = pool.lock().await;
    assert!(!pool.is_running());
    assert!(pool.websockets.iter().all(|ws| !ws.is_connected()));
}

#[tokio::test]
async fn shutdown_interrupts_an_active_watch_and_closes_the_socket() {
    use crate::constants::State;
    use wiremock::{matchers::method, Mock, MockServer, ResponseTemplate};

    let (listener, twitch, pool) = fixture().await;
    let server = MockServer::start().await;
    let watching = Arc::new(Notify::new());
    let requested = watching.clone();
    let stalled = ResponseTemplate::new(200).set_delay(Duration::from_secs(30));
    // Keep the initial inventory request from replacing the live test channel.
    Mock::given(method("POST"))
        .respond_with(stalled.clone())
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .respond_with(move |_: &wiremock::Request| {
            requested.notify_one();
            stalled.clone()
        })
        .expect(1)
        .mount(&server)
        .await;
    let channel = crate::core::twitch::drop_tests::watching(&twitch).await;
    channel.stream.unwrap().write().stream_url = Some(server.uri());
    {
        let mut client = twitch.lock().await;
        client.set_self_arc(twitch.clone()).await;
        client.auth_state.write().device_id = Some("test".into());
        client.gql_endpoint = server.uri();
        client.session = Some(reqwest::Client::builder().no_proxy().build().unwrap());
    }
    let stop = Notify::new();
    let controls = async {
        let mut peer = accept(&listener).await;
        subscription(&mut peer, "LISTEN").await;
        twitch.lock().await.change_state(State::Restart);
        watching.notified().await;
        assert_eq!(*twitch.lock().await.watching_channel.read(), Some(7));
        stop.notify_one();
        assert!(matches!(peer.next().await, Some(Ok(Message::Close(_)))));
    };
    let (result, ()) = timeout(LIMIT, async {
        tokio::join!(TwitchClient::run_until(&twitch, stop.notified()), controls)
    })
    .await
    .expect("shutdown waited for the stalled playlist");
    result.unwrap();
    assert!(!pool.lock().await.is_running());
    let client = twitch.lock().await;
    assert_eq!(client.state(), State::Exit);
    assert_eq!(*client.watching_channel.read(), None);
    assert!(client.channels.is_empty() && client.inventory.is_empty());
    assert!(client.session.is_none());
    assert!(!client.auth_state.read().is_logged_in());
    assert!(client.self_arc.read().await.is_none());
}

#[tokio::test]
async fn run_rejects_empty_access_token_before_starting_sockets() {
    let (_listener, twitch, pool) = fixture().await;
    {
        let client = twitch.lock().await;
        let mut auth = client.auth_state.write();
        auth.device_id = Some("test".into());
        auth.access_token = Some(String::new());
        client.close();
    }
    assert!(TwitchClient::run(&twitch).await.is_err());
    assert!(!pool.lock().await.is_running());
}

#[tokio::test]
async fn claim_event_from_subscribed_socket_claims_the_earned_instance_once() {
    use wiremock::{matchers::method, Mock, MockServer, ResponseTemplate};
    let (listener, twitch, pool) = fixture().await;
    crate::core::twitch::drop_tests::watching(&twitch).await;
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
            "data":{"claimDropRewards":{"status":"ELIGIBLE_FOR_ALL"}}
        }])))
        .mount(&server)
        .await;
    twitch.lock().await.gql_endpoint = server.uri();
    let mut updates = twitch.lock().await.subscribe_updates();
    let mut pool = pool.lock().await;
    pool.add_topics(HashSet::from([drops()])).unwrap();
    pool.start().await.unwrap();
    let mut peer = accept(&listener).await;
    subscription(&mut peer, "LISTEN").await;
    for topic in [
        "user-drop-events.999",
        "user-drop-events.42",
        "user-drop-events.42",
    ] {
        let instance = if topic.ends_with(".42") {
            "earned"
        } else {
            "wrong-user"
        };
        event(
            &mut peer,
            topic,
            json!({
                "type":"drop-claim",
                "data":{"drop_id":"expected","drop_instance_id":instance}
            }),
        )
        .await;
    }
    timeout(LIMIT, async {
        loop {
            updates.changed().await.unwrap();
            if twitch.lock().await.drops["expected"].base.is_claimed {
                break;
            }
        }
    })
    .await
    .expect("no confirmed claim from socket");
    pool.stop(true).await.unwrap();
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
    let payload = requests[0].body_json::<Value>().unwrap();
    assert_eq!(payload[0]["operationName"], "DropsPage_ClaimDropRewards");
    assert_eq!(payload[0]["variables"]["input"]["dropInstanceID"], "earned");
}

#[tokio::test]
async fn reload_after_failure_and_close_during_fetch_stop_the_session() {
    use crate::constants::State;
    use crate::core::twitch::InventoryStatus;
    use wiremock::{matchers::method, Mock, MockServer, ResponseTemplate};
    let (listener, twitch, pool) = fixture().await;
    let server = MockServer::start().await;
    let requested = Arc::new(Notify::new());
    let pending = requested.clone();
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(400))
        .up_to_n_times(1)
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(move |_: &wiremock::Request| {
            pending.notify_one();
            ResponseTemplate::new(200).set_delay(Duration::from_secs(15))
        })
        .expect(1)
        .mount(&server)
        .await;
    let mut updates = {
        let mut client = twitch.lock().await;
        client.auth_state.write().device_id = Some("test".into());
        client.gql_endpoint = server.uri();
        client.subscribe_updates()
    };
    let controls = async {
        let mut peer = accept(&listener).await;
        assert!(subscription(&mut peer, "LISTEN")
            .await
            .contains("user-drop-events.42"));
        updates
            .wait_for(|status| *status == InventoryStatus::Failed)
            .await
            .unwrap();
        twitch.lock().await.change_state(State::InventoryFetch);
        requested.notified().await;
        twitch.lock().await.close();
        assert!(matches!(peer.next().await, Some(Ok(Message::Close(_)))));
    };
    let (result, ()) = timeout(LIMIT, async {
        tokio::join!(TwitchClient::run(&twitch), controls)
    })
    .await
    .unwrap();
    result.unwrap();
    assert!(!pool.lock().await.is_running());
    assert!(pool.lock().await.websockets.is_empty());
    assert_eq!(twitch.lock().await.state(), State::Exit);
}
