//! Tests for `AclChannel` parsing and the ACL-aware channel priority logic
//! (`get_priority` / `should_switch`) that decides which channel to watch.

use std::collections::HashMap;
use std::sync::Arc;

use chrono::Utc;
use serde_json::json;
use tokio::sync::Mutex;
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use twitch_miner::constants::GQLQuery;
use twitch_miner::core::channel::{Channel, Stream};
use twitch_miner::core::inventory::{AclChannel, DropsCampaign};
use twitch_miner::core::twitch::{TwitchClient, WatchTimer};
use twitch_miner::settings::Settings;
use twitch_miner::utils::Game;

fn client() -> Arc<Mutex<TwitchClient>> {
    Arc::new(Mutex::new(TwitchClient::new(
        std::path::PathBuf::from("./cookies-test-unused"),
        Settings::load(),
    )))
}

fn iso(dt: chrono::DateTime<Utc>) -> String {
    dt.to_rfc3339()
}

// ---------------------------------------------------------------------------
// AclChannel::from_json
// ---------------------------------------------------------------------------

#[test]
fn test_acl_channel_accepts_numeric_id() {
    let acl = AclChannel::from_json(&json!({ "id": 12345, "name": "some_user" })).unwrap();
    assert_eq!(acl.id, 12345);
    assert_eq!(acl.login, "some_user");
    assert_eq!(acl.display_name, None);
}

#[test]
fn test_acl_channel_accepts_string_id() {
    // Twitch's GraphQL returns channel IDs as strings; the port must coerce.
    let acl = AclChannel::from_json(&json!({ "id": "12345", "name": "some_user" })).unwrap();
    assert_eq!(acl.id, 12345);
}

#[test]
fn test_acl_channel_rejects_missing_or_unparsable_id() {
    assert!(AclChannel::from_json(&json!({ "name": "some_user" })).is_none());
    assert!(AclChannel::from_json(&json!({ "id": "not-a-number", "name": "u" })).is_none());
}

#[test]
fn test_acl_channel_defaults_missing_name_to_empty() {
    // Python's `data["name"]` would raise KeyError here; the port substitutes
    // an empty string so a malformed ACL entry cannot abort the whole parse.
    let acl = AclChannel::from_json(&json!({ "id": 1 })).unwrap();
    assert_eq!(acl.login, "");
}

#[test]
fn test_acl_channel_name_prefers_display_name() {
    let with_display = AclChannel::from_json(&json!({
        "id": 1, "name": "login_name", "displayName": "Display Name"
    }))
    .unwrap();
    assert_eq!(with_display.name(), "Display Name(login_name)");

    let without_display =
        AclChannel::from_json(&json!({ "id": 1, "name": "login_name" })).unwrap();
    assert_eq!(without_display.name(), "login_name");
}

#[test]
fn test_acl_channel_parses_into_campaign() {
    let now = Utc::now();
    let data = json!({
        "id": "campaign-1",
        "name": "Test Campaign",
        "status": "CURRENT",
        "startAt": iso(now - chrono::Duration::hours(1)),
        "endAt": iso(now + chrono::Duration::hours(1)),
        "game": { "id": "12345", "displayName": "Test Game" },
        "self": { "isAccountConnected": true },
        "allow": {
            "isEnabled": true,
            "channels": [ { "id": "111", "name": "listed_user", "displayName": "Listed" } ]
        },
        "timeBasedDrops": []
    });

    let campaign = DropsCampaign::new(client(), &data, HashMap::new()).unwrap();
    assert_eq!(campaign.allowed_channels.len(), 1);
    assert_eq!(campaign.allowed_channels[0].id, 111);
    assert_eq!(campaign.allowed_channels[0].login, "listed_user");
    assert_eq!(
        campaign.allowed_channels[0].display_name.as_deref(),
        Some("Listed")
    );
}

#[test]
fn test_acl_channels_empty_when_disabled() {
    // Mirrors inventory.py:353-357 -- `isEnabled: false` yields an empty list,
    // which makes the ACL check a no-op.
    let now = Utc::now();
    let data = json!({
        "id": "campaign-1",
        "name": "Test Campaign",
        "status": "CURRENT",
        "startAt": iso(now - chrono::Duration::hours(1)),
        "endAt": iso(now + chrono::Duration::hours(1)),
        "game": { "id": "12345", "displayName": "Test Game" },
        "self": { "isAccountConnected": true },
        "allow": {
            "isEnabled": false,
            "channels": [ { "id": "111", "name": "listed_user" } ]
        },
        "timeBasedDrops": []
    });

    let campaign = DropsCampaign::new(client(), &data, HashMap::new()).unwrap();
    assert!(campaign.allowed_channels.is_empty());
}

// ---------------------------------------------------------------------------
// Channel priority / should_switch
// ---------------------------------------------------------------------------

/// A channel playing `game_id`, marked online with drops enabled.
fn channel_with_game(id: i64, login: &str, game_id: u64, acl_based: bool) -> Channel {
    channel_playing(id, login, Game::new(game_id, format!("Game {}", game_id)), acl_based)
}

/// A channel whose stream carries an explicit `Game`, so tests can vary the
/// name/slug independently of the id.
fn channel_playing(
    id: i64,
    login: &str,
    game: Game,
    acl_based: bool,
) -> Channel {
    let mut channel = Channel::new(client(), id, login.to_string(), None, acl_based);
    let stream = Stream::new(
        Arc::new(parking_lot::RwLock::new(channel.clone())),
        1,
        Some(game),
        1,
        "test".to_string(),
        true,
    );
    channel.set_stream(stream);
    channel
}

fn campaign_json(game_id: u64) -> serde_json::Value {
    let now = Utc::now();
    json!({
        "id": format!("campaign-{}", game_id),
        "name": "Test Campaign",
        "status": "CURRENT",
        "startAt": iso(now - chrono::Duration::hours(1)),
        "endAt": iso(now + chrono::Duration::hours(1)),
        "game": { "id": format!("{}", game_id), "displayName": format!("Game {}", game_id) },
        "self": { "isAccountConnected": true },
        "timeBasedDrops": [
            {
                "id": "d1",
                "name": "Drop 1",
                "startAt": iso(now - chrono::Duration::hours(1)),
                "endAt": iso(now + chrono::Duration::hours(1)),
                "requiredMinutesWatched": 60,
                "self": { "currentMinutesWatched": 0 },
                "benefitEdges": [
                    { "benefit": {
                        "id": "b1", "name": "B", "distributionType": "ENTITLEMENT",
                        "imageAssetURL": null
                    }}
                ]
            }
        ]
    })
}

/// A client whose `wanted_games` is `[Game 1, Game 2]` and whose inventory holds
/// a campaign for each, so priority order is fully determined by test input.
fn client_with_priorities() -> Arc<Mutex<TwitchClient>> {
    let client = client();
    let mut guard = client.try_lock().expect("unlocked");
    guard.wanted_games = vec![
        Game::new(1, "Game 1".to_string()),
        Game::new(2, "Game 2".to_string()),
    ];
    // `can_watch`/`get_active_campaign` iterate `inventory` (a Vec), while
    // `campaigns` is the separate id-keyed lookup. Both must be populated.
    guard.inventory = [1u64, 2u64]
        .iter()
        .map(|&gid| {
            DropsCampaign::new(Arc::clone(&client), &campaign_json(gid), HashMap::new()).unwrap()
        })
        .collect();
    guard.campaigns = guard
        .inventory
        .iter()
        .map(|c| (c.id.clone(), c.clone()))
        .collect();
    drop(guard);
    client
}

#[test]
fn test_get_priority_is_index_of_game_in_wanted_games() {
    let client = client_with_priorities();
    let guard = client.try_lock().unwrap();

    let first = channel_with_game(1, "a", 1, false);
    let second = channel_with_game(2, "b", 2, false);

    assert_eq!(guard.get_priority(&first), 0);
    assert_eq!(guard.get_priority(&second), 1);
    assert_eq!(guard.get_priority(&first), guard.get_priority(&first));
}

#[test]
fn test_get_priority_is_max_for_unwanted_game() {
    let client = client_with_priorities();
    let guard = client.try_lock().unwrap();

    let unwanted = channel_with_game(3, "c", 999, false);
    assert_eq!(guard.get_priority(&unwanted), i64::MAX);
}

// Python compares games by id here (`game not in self.wanted_games`,
// reference_app/twitch.py:658), not by name. A name-based comparison returns
// MAX for a wanted game whose display name differs from the stored one.
#[test]
fn test_get_priority_matches_by_id_when_names_differ() {
    let client = client_with_priorities();
    let guard = client.try_lock().unwrap();

    // wanted_games holds id 1 under the name "Game 1"; the channel reports the
    // same id under a different display name.
    let channel = channel_playing(1, "a", Game::new(1, "Totally Different".to_string()), false);
    assert_eq!(guard.get_priority(&channel), 0);
}

#[test]
fn test_get_priority_matches_by_id_when_slug_differs() {
    let client = client_with_priorities();
    let guard = client.try_lock().unwrap();

    let channel = channel_playing(
        2,
        "b",
        Game {
            id: 2,
            name: "Game 2".to_string(),
            slug: Some("unexpected-slug".to_string()),
        },
        false,
    );
    assert_eq!(guard.get_priority(&channel), 1);
}

#[test]
fn test_should_switch_accepts_when_nothing_watched() {
    let client = client_with_priorities();
    let guard = client.try_lock().unwrap();

    // With no watched channel, any watchable channel is a valid switch target.
    let candidate = channel_with_game(1, "a", 1, false);
    assert!(guard.should_switch(&candidate, None));
}

#[test]
fn test_should_switch_rejects_offline_candidate() {
    let client = client_with_priorities();
    let guard = client.try_lock().unwrap();

    // A channel with no stream is offline, so it can never be a switch target.
    let offline = Channel::new(Arc::clone(&client), 7, "offline_user".to_string(), None, false);
    assert!(!guard.can_watch(&offline));
    assert!(!guard.should_switch(&offline, None));
}

#[test]
fn test_should_switch_prefers_higher_priority_game() {
    let client = client_with_priorities();
    let guard = client.try_lock().unwrap();

    let high = channel_with_game(1, "a", 1, false); // priority 0
    let low = channel_with_game(2, "b", 2, false); // priority 1

    // Watching the lower-priority game, the higher-priority channel wins.
    assert!(guard.should_switch(&high, Some(&low)));
    // ...and the reverse is not a switch.
    assert!(!guard.should_switch(&low, Some(&high)));
}

#[test]
fn test_should_switch_breaks_priority_tie_in_favor_of_acl_channel() {
    let client = client_with_priorities();
    let guard = client.try_lock().unwrap();

    // Same game -> same priority; ACL-based beats non-ACL.
    let acl = channel_with_game(1, "acl_user", 1, true);
    let plain = channel_with_game(2, "plain_user", 1, false);

    assert!(guard.should_switch(&acl, Some(&plain)));
    assert!(!guard.should_switch(&plain, Some(&acl)));
}

#[test]
fn test_should_switch_always_accepts_when_watched_channel_unwatchable() {
    let client = client_with_priorities();
    let guard = client.try_lock().unwrap();

    // If the watched channel is no longer watchable (e.g. it went offline),
    // any candidate is accepted regardless of priority.
    let offline_watched =
        Channel::new(Arc::clone(&client), 9, "gone_user".to_string(), None, false);
    let low_priority = channel_with_game(2, "b", 2, false);

    assert!(guard.should_switch(&low_priority, Some(&offline_watched)));
}
// ---------------------------------------------------------------------------
// Stream::gql_payload — the SendEvents mutation
// ---------------------------------------------------------------------------
//
// Python's Stream.gql_payload (reference_app/channel.py:75-85) builds a
// `GQLQuery` (constants.py:269-280): a RAW mutation string plus variables of
// the form `{"input": {"data": <gzip+b64>, "repository": "twilight",
// "encoding": "GZIP_B64"}}`. It is deliberately *not* a persisted query.

#[test]
fn test_gql_payload_sends_raw_send_events_mutation() {
    let channel = channel_with_game(1, "some_user", 1, false);
    let stream = channel.stream.clone().unwrap();
    let payload = stream.read().gql_payload(42).unwrap();

    // The raw mutation must be present, not an empty string.
    let query = payload.query;
    assert!(
        query.contains("mutation SendEvents($input: SendSpadeEventsInput!)"),
        "payload is missing the SendEvents mutation declaration: {:?}",
        query
    );
    assert!(
        query.contains("sendSpadeEvents(input: $input)"),
        "payload is missing the sendSpadeEvents field: {:?}",
        query
    );
    assert!(
        query.contains("statusCode"),
        "payload is missing the statusCode selection: {:?}",
        query
    );
}

#[test]
fn test_gql_query_is_not_a_persisted_query() {
    // A persisted query advertises a sha256 hash; GQLQuery has no such field,
    // so the operation name must be inferred from the inline query text.
    let q = GQLQuery::new("mutation Foo { ok }", "ZGF0YQ==");
    assert!(q.query.contains("mutation Foo"));
    assert!(q.variables.get("extensions").is_none());
}

#[test]
fn test_persisted_query_serializes_without_query_key() {
    use twitch_miner::constants::GQLPersistedQuery;
    use twitch_miner::core::twitch::GQLOperation;

    // Python's GQLPersistedQuery is a dict with only operationName +
    // extensions (reference_app/constants.py:283-295), so no "query" key may
    // be sent. Emitting `"query": ""` alongside a persisted hash makes Twitch
    // treat the operation as inline and reject it.
    let p = GQLPersistedQuery::new("MyOperation", "deadbeef");
    let json = GQLOperation::from_persisted(&p).to_json();

    assert!(
        json.get("query").is_none(),
        "persisted query must not emit a `query` key, got {}",
        json
    );
    assert_eq!(json["operationName"], "MyOperation");
    assert_eq!(json["extensions"]["persistedQuery"]["sha256Hash"], "deadbeef");
}

#[test]
fn test_gql_payload_variables_use_gzip_b64_encoding() {
    let channel = channel_with_game(1, "some_user", 1, false);
    let stream = channel.stream.clone().unwrap();
    let payload = stream.read().gql_payload(42).unwrap();

    let input = &payload.variables["input"];

    // Python sends `data`/`repository`/`encoding`, NOT an `events` array.
    assert!(
        input.get("data").is_some(),
        "variables.input must contain a `data` field, got {}",
        input
    );
    assert_eq!(input["repository"], "twilight");
    assert_eq!(input["encoding"], "GZIP_B64");
    assert!(
        input.get("events").is_none(),
        "variables.input must not contain an `events` array, got {}",
        input
    );
}

#[test]
fn test_gql_payload_data_is_valid_gzip_base64() {
    use base64::Engine;
    use flate2::read::GzDecoder;
    use std::io::Read;

    let channel = channel_with_game(1, "some_user", 1, false);
    let stream = channel.stream.clone().unwrap();
    let payload = stream.read().gql_payload(42).unwrap();

    let encoded = payload.variables["input"]["data"]
        .as_str()
        .unwrap()
        .to_string();

    let decoded = base64::engine::general_purpose::STANDARD
        .decode(&encoded)
        .expect("data must be valid base64");
    let mut gz = GzDecoder::new(&decoded[..]);
    let mut json = String::new();
    gz.read_to_string(&mut json).expect("data must be valid gzip");

    // The round-tripped payload is the minute-watched event list.
    let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
    let events = parsed.as_array().expect("payload must be a list");
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["event"], "minute-watched");
    assert_eq!(events[0]["properties"]["channel"], "some_user");
    assert_eq!(events[0]["properties"]["user_id"], 42);
}

#[test]
fn test_gql_payload_serializes_without_extensions() {
    let channel = channel_with_game(1, "some_user", 1, false);
    let stream = channel.stream.clone().unwrap();
    let payload = stream.read().gql_payload(42).unwrap();

    let op = twitch_miner::core::twitch::GQLOperation::from_gql_query(&payload);
    let json = op.to_json();

    // A raw query must not ship a persistedQuery extensions block.
    assert!(
        json.get("extensions").is_none(),
        "raw query must not emit extensions, got {}",
        json
    );
    assert!(json["query"].as_str().unwrap().contains("sendSpadeEvents"));
    assert_eq!(json["variables"]["input"]["encoding"], "GZIP_B64");
}

#[test]
fn test_remove_url_keys_matches_python_semantics() {
    // The pattern "url": ?".+}", requires a LITERAL double-quote between } and ,
    // (chars: " u r l " : <sp>? " . + } " ,). It therefore only matches MALFORMED
    // JSON where the url value carries a stray trailing quote — the duplicate-quote
    // case described at reference_app/channel.py:454-456. Well-formed entries like
    // {"url":"a.ts"}, never match; those are left for serde_json::from_str to parse.
    //
    // Minimal malformed shape the pattern CAN match: "url": "abc"}",
    let malformed = r#""url": "abc"}","#;
    assert!(
        twitch_miner::core::channel::remove_url_keys(malformed).is_empty(),
        "malformed url entry should be stripped"
    );

    // Well-formed JSON is untouched (no stray quote after }), so it survives for
    // the JSON parser downstream.
    let well_formed = r#"{"url":"https://a/1.ts","f":"2"},"#;
    assert_eq!(
        twitch_miner::core::channel::remove_url_keys(well_formed),
        well_formed,
        "well-formed url entry must not be stripped"
    );
}

// --- WatchTimer (headless stand-in for the GUI countdown) ---

#[test]
fn test_watch_timer_fresh_is_almost_done() {
    // A fresh timer has no live countdown, mirroring Python's
    // `_timer_task is None` branch, so `minute_almost_done()` is true.
    let timer = WatchTimer::new();
    assert!(timer.minute_almost_done());
    assert!(timer.seconds_remaining().is_none());
}

#[test]
fn test_watch_timer_after_start_is_not_almost_done() {
    // Once a countdown is armed with a full minute on the clock, we are not
    // near the ALMOST_DONE_SECONDS threshold yet.
    let mut timer = WatchTimer::new();
    timer.start_minute();
    let remaining = timer.seconds_remaining().expect("deadline should be armed");
    assert!(
        remaining > twitch_miner::constants::ALMOST_DONE_SECONDS,
        "fresh minute should have more than ALMOST_DONE_SECONDS left, got {remaining}"
    );
    assert!(!timer.minute_almost_done());
}

#[test]
fn test_watch_timer_start_minute_is_idempotent() {
    // Regression: `start_minute` must NOT reset a live countdown on every call.
    // Python's `start_timer` only re-arms when `_timer_task is None`; the Rust
    // port re-arms only once the current minute is (almost) done. Without this,
    // the watch loop reset the deadline each iteration and `minute_almost_done`
    // never fired.
    let mut timer = WatchTimer::new();
    timer.start_minute();
    // Let ~1s elapse so the countdown is observably in progress, then call
    // `start_minute` again. It should leave the existing deadline untouched.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let before = timer.seconds_remaining().unwrap();
    timer.start_minute();
    let after = timer.seconds_remaining().unwrap();
    // The deadline was NOT reset, so remaining time did not jump back up.
    assert!(
        after <= before,
        "start_minute reset a live countdown: before={before}, after={after}"
    );
}

#[test]
fn test_watch_timer_stop_makes_almost_done() {
    // `stop_minute` clears the deadline, returning to the `_timer_task is None`
    // state where `minute_almost_done()` is always true.
    let mut timer = WatchTimer::new();
    timer.start_minute();
    assert!(!timer.minute_almost_done());
    timer.stop_minute();
    assert!(timer.minute_almost_done());
    assert!(timer.seconds_remaining().is_none());
}

// ---------------------------------------------------------------------------
// update_stream — the twitch-lock re-lock (non-reentrant deadlock)
// ---------------------------------------------------------------------------
//
// `Channel::update_stream` used to hold the client mutex across
// `on_channel_update`, which re-locks the *same* client to call `watch`
// (twitch.rs:1783 / :1822). `tokio::sync::Mutex` is not reentrant, so the guard
// had to be dropped before that call. This test drives the real `update_stream`
// against a local mock GQL server and asserts it completes (and actually
// switches) within a bounded time. With the fix reverted — i.e. the client lock
// held across `on_channel_update` — the re-lock parks forever and the timeout
// fires, so this test fails against the unfixed code.

#[tokio::test(flavor = "current_thread", start_paused = false)]
async fn test_update_stream_completes_without_reentrant_deadlock() {
    let server = MockServer::start().await;

    // `get_stream` reads `pointer("/data/user")` and requires a non-null
    // `stream`. Playing game 1 with drops enabled makes the channel watchable
    // (matches the game-1 campaign), so `on_channel_update` reaches the
    // `client.lock().await.watch(..)` branch that re-locks the client.
    Mock::given(method("POST"))
        .and(path("/gql"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": {
                "user": {
                    "displayName": "online_user",
                    "stream": { "id": 1 },
                    "broadcastSettings": {
                        "title": "live now",
                        "game": { "id": "1", "displayName": "Game 1" }
                    }
                }
            }
        })))
        .mount(&server)
        .await;

    let client = client_with_priorities();
    {
        let mut guard = client.lock().await;
        guard.gql_endpoint = format!("{}/gql", server.uri());
        guard.settings.write().set_available_drops_check(false);
    }

    // Start offline so `update_stream` transitions None -> Some and takes the
    // "going ONLINE" branch.
    let channel = Arc::new(Mutex::new(Channel::new(
        Arc::clone(&client),
        1,
        "online_user".to_string(),
        None,
        false,
    )));
    client.lock().await.channels.insert(1, Arc::clone(&channel));

    let result = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        channel.lock().await.update_stream(&client).await
    })
    .await;

    assert!(
        result.is_ok(),
        "update_stream deadlocked re-locking the client mutex across on_channel_update"
    );
    let online = result.unwrap().expect("update_stream returned Err");
    assert!(online, "channel should be online after update_stream");

    // The online branch must have actually switched to the channel.
    let watched = *client.lock().await.watching_channel.read();
    assert_eq!(watched, Some(1), "going-online channel was not watched");
    assert_eq!(
        client.lock().await.state(),
        twitch_miner::constants::State::Restart
    );
}

async fn usher_session(server: &MockServer) -> reqwest::Client {
    use tokio::net::{TcpListener, TcpStream};
    use tokio_rustls::{rustls, TlsAcceptor};

    let host = "usher.ttvnw.net";
    let key = rcgen::generate_simple_self_signed(vec![host.to_owned()]).unwrap();
    let cert = key.cert.der();
    let provider = rustls::crypto::aws_lc_rs::default_provider();
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![cert.clone()],
            rustls::pki_types::PrivatePkcs8KeyDer::from(key.signing_key.serialize_der()).into(),
        )
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let upstream = *server.address();
    tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let mut tls = TlsAcceptor::from(Arc::new(config))
            .accept(socket)
            .await
            .unwrap();
        let mut mock = TcpStream::connect(upstream).await.unwrap();
        let _ = tokio::io::copy_bidirectional(&mut tls, &mut mock).await;
    });

    reqwest::Client::builder()
        .no_proxy()
        .resolve(host, address)
        .add_root_certificate(reqwest::Certificate::from_der(cert).unwrap())
        .timeout(std::time::Duration::from_secs(5))
        .build()
        .unwrap()
}

async fn playback_stream(server: &MockServer, qualities: &str) -> Stream {
    Mock::given(method("POST"))
        .and(path("/gql"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
            "data": {"streamPlaybackAccessToken": {"value": "token123", "signature": "sig456"}}
        }])))
        .expect(1)
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(header("host", "usher.ttvnw.net"))
        .and(path("/api/channel/hls/online_user.m3u8"))
        .and(query_param("sig", "sig456"))
        .and(query_param("token", "token123"))
        .respond_with(ResponseTemplate::new(200).set_body_string(qualities))
        .expect(1)
        .mount(server)
        .await;

    let channel = channel_with_game(1, "online_user", 1, false);
    let session = usher_session(server).await;
    {
        let mut twitch = channel.twitch.lock().await;
        twitch.gql_endpoint = format!("{}/gql", server.uri());
        twitch.session = Some(session);
    }
    Stream::new(
        Arc::new(parking_lot::RwLock::new(channel)),
        1,
        None,
        1,
        "test".into(),
        true,
    )
}

#[tokio::test]
async fn test_get_stream_url_merges_playback_variables_and_caches_signed_url() {
    let server = MockServer::start().await;
    let url = "https://usher.ttvnw.net/api/channel/hls/online_user.m3u8?sig=sig456&token=token123";
    let mut stream = playback_stream(&server, url).await;

    assert_eq!(stream.get_stream_url().await.unwrap().as_deref(), Some(url));
    assert_eq!(stream.stream_url.as_deref(), Some(url));
    assert_eq!(stream.get_stream_url().await.unwrap().as_deref(), Some(url));

    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 2);
    let body = requests[0].body_json::<serde_json::Value>().unwrap();
    assert_eq!(body[0]["operationName"], "PlaybackAccessToken");
    assert_eq!(
        body[0]["variables"],
        json!({
            "isLive": true,
            "isVod": false,
            "login": "online_user",
            "platform": "web",
            "playerType": "site",
            "vodID": ""
        })
    );
}

#[test]
fn test_persisted_operation_merges_nested_overrides() {
    use twitch_miner::constants::GQLPersistedQuery;
    use twitch_miner::core::twitch::GQLOperation;

    let template = GQLPersistedQuery::new("Directory", "hash")
        .with_variables(json!({"options": {"sort": "VIEWER_COUNT", "tags": []}}));
    let operation = GQLOperation::from_persisted(&template)
        .with_variables(json!({"options": {"tags": ["DropsEnabled"]}}));
    assert_eq!(
        operation.to_json()["variables"]["options"],
        json!({"sort": "VIEWER_COUNT", "tags": ["DropsEnabled"]})
    );
}

#[tokio::test]
async fn test_get_stream_url_selects_last_quality_from_non_json() {
    let server = MockServer::start().await;
    let mut stream = playback_stream(
        &server,
        "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=5000\nhttps://cdn.test/high.m3u8\n\
         #EXT-X-STREAM-INF:BANDWIDTH=500\nhttps://cdn.test/low.m3u8\n\n",
    )
    .await;
    let url = stream.get_stream_url().await.unwrap();
    assert_eq!(url.as_deref(), Some("https://cdn.test/low.m3u8"));
    assert_eq!(stream.stream_url, url);
}

#[tokio::test]
async fn test_get_stream_url_json_without_error_returns_none_but_stays_online() {
    let server = MockServer::start().await;
    let mut stream = playback_stream(&server, r#"{"message":"unavailable"}"#).await;
    assert_eq!(stream.get_stream_url().await.unwrap(), None);
    assert!(stream.stream_url.is_none());
    assert!(stream.channel.read().online());
}

#[derive(Clone, Default)]
struct WatchLog(Arc<parking_lot::Mutex<Vec<u8>>>);

impl std::io::Write for WatchLog {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn capture_watch_log() -> (WatchLog, tracing::subscriber::DefaultGuard) {
    let log = WatchLog::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .without_time()
        .with_ansi(false)
        .with_target(false)
        .with_writer(move || writer.clone())
        .finish();
    (log, tracing::subscriber::set_default(subscriber))
}

#[tokio::test]
async fn test_get_stream_url_warns_and_sets_offline_on_first_json_error() {
    let server = MockServer::start().await;
    let mut stream = playback_stream(&server, r#"[{"error":"offline"},{"error":"other"}]"#).await;
    assert!(stream.channel.read().online());
    let (log, _guard) = capture_watch_log();

    assert_eq!(stream.get_stream_url().await.unwrap(), None);
    assert!(stream.stream_url.is_none());
    assert!(stream.channel.read().offline());
    let output = String::from_utf8(log.0.lock().clone()).unwrap();
    assert!(
        output.contains("WARN") && output.contains("offline"),
        "{output}"
    );
    assert!(!output.contains("other"));
}

#[tokio::test]
async fn test_waiting_for_watched_channel_does_not_block_client_updates() {
    let client = client_with_priorities();
    let current = Arc::new(Mutex::new(channel_with_game(2, "current", 2, false)));
    let candidate = channel_with_game(1, "better", 1, false);
    {
        let mut guard = client.lock().await;
        guard.channels.insert(2, Arc::clone(&current));
        *guard.watching_channel.write() = Some(2);
    }
    let busy = current.lock().await;
    let update = async {
        tokio::task::yield_now().await;
        let guard = client.lock().await;
        assert!(guard.can_watch(&busy));
        drop(busy);
    };
    let online =
        TwitchClient::on_channel_update(&client, &candidate, None, candidate.stream.clone());
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        tokio::join!(online, update);
    })
    .await
    .expect("online callback held the client while waiting for the watched channel");
    assert_eq!(*client.lock().await.watching_channel.read(), Some(1));
}

async fn delayed_gql(server: &MockServer) -> Arc<tokio::sync::Notify> {
    let request = Arc::new(tokio::sync::Notify::new());
    let received = Arc::clone(&request);
    Mock::given(method("POST"))
        .and(path("/gql"))
        .respond_with(move |_: &wiremock::Request| {
            received.notify_one();
            ResponseTemplate::new(200).set_delay(std::time::Duration::from_secs(10))
        })
        .expect(1)
        .mount(server)
        .await;
    request
}

#[tokio::test(start_paused = true)]
async fn test_delayed_online_check_can_be_cancelled_by_stream_down() {
    use std::time::Duration;
    use twitch_miner::constants::ONLINE_DELAY_SECONDS;

    let server = MockServer::start().await;
    let request = delayed_gql(&server).await;
    let twitch = client();
    let channel = Arc::new(Mutex::new(Channel::new(
        Arc::clone(&twitch),
        1,
        "pending".into(),
        None,
        false,
    )));
    {
        let mut client = twitch.lock().await;
        client.gql_endpoint = format!("{}/gql", server.uri());
        client.channels.insert(1, Arc::clone(&channel));
    }
    channel.lock().await.check_online(&twitch);
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(ONLINE_DELAY_SECONDS)).await;
    tokio::time::resume();
    let down = json!({"type": "stream-down"});
    tokio::time::timeout(Duration::from_secs(2), async {
        request.notified().await;
        TwitchClient::process_stream_state(&twitch, 1, &down)
            .await
            .unwrap();
        assert!(channel.lock().await.offline());
    })
    .await
    .expect("stream-down could not cancel a pending online check");
}

#[tokio::test]
async fn test_playback_request_keeps_stream_and_client_available() {
    let server = MockServer::start().await;
    let request = delayed_gql(&server).await;
    let mut channel = channel_with_game(1, "online", 1, false);
    let twitch = Arc::clone(&channel.twitch);
    twitch.lock().await.gql_endpoint = format!("{}/gql", server.uri());
    let stream = channel.stream.clone().unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        tokio::select! {
            _ = channel.send_watch() => panic!("watch ended before the server replied"),
            _ = async {
                request.notified().await;
                assert!(stream.try_write().is_some());
                assert!(twitch.try_lock().is_ok());
            } => {}
        }
    })
    .await
    .expect("playback request never reached the server");
}

#[tokio::test]
async fn test_progress_does_not_block_a_channel_update_waiting_for_the_client() {
    let client = client_with_priorities();
    let channel = Arc::new(Mutex::new(channel_with_game(1, "online", 1, false)));
    {
        let mut guard = client.lock().await;
        guard.channels.insert(1, Arc::clone(&channel));
        *guard.watching_channel.write() = Some(1);
    }
    let message = json!({
        "type": "drop-progress",
        "data": {"drop_id": "d1", "current_progress_min": 5, "required_progress_min": 60}
    });
    let busy = channel.lock().await;
    let update = async {
        tokio::task::yield_now().await;
        let guard = client.lock().await;
        assert!(guard.can_watch(&busy));
        drop(busy);
    };
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        let (result, ()) = tokio::join!(TwitchClient::process_drops(&client, 1, &message), update);
        result.unwrap();
    })
    .await
    .expect("progress held the client while waiting for the channel");
    assert_eq!(
        client.lock().await.drop_progress.read()["d1"].current_minutes,
        5
    );
}

#[tokio::test]
async fn test_send_watch_without_stream_returns_false() {
    let mut channel = Channel::new(client(), 1, "offline_user".into(), None, false);
    assert!(!channel.send_watch().await);
}

#[tokio::test]
async fn test_send_watch_without_stream_url_stops_after_qualities() {
    let server = MockServer::start().await;
    let stream = playback_stream(&server, r#"{"message":"unavailable"}"#).await;
    let mut channel = stream.channel.read().clone();
    channel.set_stream(stream);

    assert!(!channel.send_watch().await);
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
}

#[tokio::test]
async fn test_send_watch_missing_playback_token_returns_false() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/gql"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{"data": {}}])))
        .expect(1)
        .mount(&server)
        .await;
    let mut channel = channel_with_game(1, "online_user", 1, false);
    channel.twitch.lock().await.gql_endpoint = format!("{}/gql", server.uri());

    assert!(!channel.send_watch().await);
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

async fn mock_playlist(server: &MockServer, response: ResponseTemplate) -> String {
    Mock::given(method("GET"))
        .and(path("/playlist.m3u8"))
        .and(header("connection", "close"))
        .respond_with(response)
        .expect(1)
        .mount(server)
        .await;
    format!("{}/playlist.m3u8", server.uri())
}

async fn playlist(server: &MockServer, response: ResponseTemplate) -> Channel {
    let url = mock_playlist(server, response).await;
    let channel = channel_with_game(1, "online_user", 1, false);
    channel.stream.as_ref().unwrap().write().stream_url = Some(url);
    channel
}

async fn short_timeout(channel: &Channel) {
    channel.twitch.lock().await.session = Some(
        reqwest::Client::builder()
            .no_proxy()
            .timeout(std::time::Duration::from_millis(250))
            .build()
            .unwrap(),
    );
}

#[tokio::test]
async fn test_send_watch_playlist_transport_error_returns_false() {
    let server = MockServer::start().await;
    let response = ResponseTemplate::new(200).set_delay(std::time::Duration::from_secs(5));
    let mut channel = playlist(&server, response).await;
    short_timeout(&channel).await;
    assert!(!channel.send_watch().await);
}

#[tokio::test]
async fn test_send_watch_rejects_http_400_before_probing_chunks() {
    let server = MockServer::start().await;
    let body = format!("#EXTM3U\n{}/chunk.ts", server.uri());
    let mut channel = playlist(&server, ResponseTemplate::new(400).set_body_string(body)).await;

    assert!(!channel.send_watch().await);
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

#[tokio::test]
async fn test_send_watch_unreadable_playlist_returns_false() {
    let server = MockServer::start().await;
    let response = ResponseTemplate::new(200)
        .insert_header("content-encoding", "gzip")
        .set_body_bytes(b"invalid gzip");
    let mut channel = playlist(&server, response).await;
    assert!(!channel.send_watch().await);
}

#[tokio::test]
async fn test_send_watch_strips_malformed_url_before_decoding_json() {
    let server = MockServer::start().await;
    let body = r#"{"url": "broken"}","error":"expired"}"#;
    assert!(serde_json::from_str::<serde_json::Value>(body).is_err());
    let mut channel = playlist(&server, ResponseTemplate::new(200).set_body_string(body)).await;
    let (log, _guard) = capture_watch_log();

    assert!(!channel.send_watch().await);
    let output = String::from_utf8(log.0.lock().clone()).unwrap();
    assert!(output.contains("expired"), "{output}");
}

#[tokio::test]
async fn test_send_watch_logs_only_the_first_json_error() {
    let server = MockServer::start().await;
    let response = ResponseTemplate::new(200)
        .set_body_json(json!([{"error": "first failure"}, {"error": "second failure"}]));
    let mut channel = playlist(&server, response).await;
    let (log, _guard) = capture_watch_log();

    assert!(!channel.send_watch().await);
    let output = String::from_utf8(log.0.lock().clone()).unwrap();
    assert!(output.contains("first failure"), "{output}");
    assert!(!output.contains("second failure"));
}

#[tokio::test]
async fn test_send_watch_rejects_json_even_without_error() {
    let server = MockServer::start().await;
    let response = ResponseTemplate::new(200).set_body_json(json!({"message": "unavailable"}));
    let mut channel = playlist(&server, response).await;
    assert!(!channel.send_watch().await);
}

#[tokio::test]
async fn test_send_watch_chunk_transport_error_returns_false() {
    let server = MockServer::start().await;
    let chunk = format!("{}/chunk.ts", server.uri());
    let mut channel = playlist(&server, ResponseTemplate::new(200).set_body_string(chunk)).await;
    short_timeout(&channel).await;
    Mock::given(method("HEAD"))
        .and(path("/chunk.ts"))
        .respond_with(ResponseTemplate::new(200).set_delay(std::time::Duration::from_secs(5)))
        .expect(1)
        .mount(&server)
        .await;
    assert!(!channel.send_watch().await);
}

#[tokio::test]
async fn test_send_watch_stops_at_first_non_200_head() {
    let server = MockServer::start().await;
    let body = format!("#EXTM3U\n{0}/one.ts\n{0}/two.ts", server.uri());
    let mut channel = playlist(&server, ResponseTemplate::new(200).set_body_string(body)).await;
    Mock::given(method("HEAD"))
        .and(path("/one.ts"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;

    assert!(!channel.send_watch().await);
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
}

#[tokio::test]
async fn test_send_watch_probes_every_chunk_in_playlist_order() {
    let server = MockServer::start().await;
    let body = format!(
        "#EXTM3U\n#EXTINF:2,\n{0}/one.ts\n#EXTINF:2,\n{0}/two.ts\n",
        server.uri()
    );
    let url = mock_playlist(&server, ResponseTemplate::new(200).set_body_string(body)).await;
    let stream = playback_stream(&server, &format!("#EXTM3U\n{url}")).await;
    let mut channel = stream.channel.read().clone();
    channel.set_stream(stream);
    Mock::given(method("HEAD"))
        .respond_with(ResponseTemplate::new(200))
        .expect(2)
        .mount(&server)
        .await;

    assert!(channel.send_watch().await);
    let requests = server.received_requests().await.unwrap();
    let paths: Vec<_> = requests.iter().map(|r| r.url.path()).collect();
    assert_eq!(
        paths,
        [
            "/gql",
            "/api/channel/hls/online_user.m3u8",
            "/playlist.m3u8",
            "/one.ts",
            "/two.ts"
        ]
    );
}

#[tokio::test]
async fn graphql_diagnostics_identify_failures_without_logging_request_or_response_secrets() {
    use twitch_miner::core::twitch::GQLOperation;

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"data":{"currentUser":{"dropCampaigns":[]}}},
            {"errors":[{"message":"unauthorized secret-response"}]}
        ])))
        .mount(&server)
        .await;
    let twitch = client();
    let mut client = twitch.lock().await;
    client.gql_endpoint = server.uri();
    client.auth_state.write().access_token = Some("secret-token".into());
    let queries = &client.gql_queries;
    let operations = vec![
        GQLOperation::from_persisted(&queries["Campaigns"]),
        GQLOperation::from_persisted(&queries["CampaignDetails"])
            .with_variables(json!({"dropID":"secret-variable"})),
    ];
    let (log, _guard) = capture_watch_log();
    let result = client.gql_request(operations).await;
    let output = String::from_utf8(log.0.lock().clone()).unwrap();
    for field in ["DropCampaignDetails", "batch_index=1", "attempt=1", "elapsed_ms="] {
        assert!(output.contains(field), "{output}");
    }
    assert!(!output.contains("secret"));
    assert!(result.is_err());
}
