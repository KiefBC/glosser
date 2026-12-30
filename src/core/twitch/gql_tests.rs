use super::*;
use crate::settings::Settings;
use serde_json::{json, Value};
use tokio::{sync::Mutex, time::timeout};
use wiremock::{matchers::method, Mock, MockServer, Request, ResponseTemplate};

fn client(server: &MockServer) -> TwitchClient {
    let mut c = TwitchClient::new("unused".into(), Settings::load());
    c.settings.write().set_auto_claim(true);
    c.gql_endpoint = server.uri();
    let mut auth = c.auth_state.write();
    auth.user_id = Some(42);
    auth.device_id = Some("test".into());
    auth.access_token = Some("secret-token".into());
    drop(auth);
    c
}

fn op(key: &str) -> GQLOperation {
    GQLOperation::from_persisted(&gql_queries()[key])
}

#[cfg(windows)]
#[tokio::test]
async fn windows_inventory_offers_http2_and_http1_fallback() {
    use tokio::net::TcpListener;
    use tokio_rustls::LazyConfigAcceptor;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut twitch = TwitchClient::new("unused".into(), Settings::load());
    twitch.gql_endpoint = format!("https://{}/gql", listener.local_addr().unwrap());
    twitch.session = Some(Client::builder().no_proxy().build().unwrap());

    // Read the TLS offer locally, before a certificate or any HTTP data is exchanged.
    let handshake = async {
        let (socket, _) = listener.accept().await.unwrap();
        let start = LazyConfigAcceptor::new(Default::default(), socket)
            .await
            .unwrap();
        let hello = start.client_hello();
        let mut protocols = hello
            .alpn()
            .expect("inventory requests must negotiate HTTP");
        assert_eq!(protocols.next(), Some(b"h2".as_slice()));
        assert!(protocols.any(|protocol| protocol == b"http/1.1"));
    };
    tokio::select! {
        result = timeout(Duration::from_secs(5), handshake) => result.unwrap(),
        _ = twitch.gql_request(vec![op("Inventory")]) => panic!("missing TLS handshake"),
    }
}

fn service_error() -> Value {
    json!({"data":null,"errors":[{"message":"service error"}]})
}

async fn fixed(response: Value) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(response))
        .mount(&server)
        .await;
    server
}

#[tokio::test]
async fn retries_only_incomplete_reads_and_restores_original_positions() {
    let server = MockServer::start().await;
    let success = json!({"data":{"claimDropRewards":{"status":"ELIGIBLE_FOR_ALL"}}});
    let dashboard = json!({"data":{"currentUser":{"dropCampaigns":[]}}});
    let inventory = json!({"data":{"currentUser":{"inventory":{"dropCampaignsInProgress":[],"gameEventDrops":[]}}}});
    let first = json!([success, service_error(), inventory]);
    let second = json!([dashboard]);
    Mock::given(method("POST"))
        .respond_with(move |req: &Request| {
            let body = req.body_json::<Vec<Value>>().unwrap();
            ResponseTemplate::new(200).set_body_json(if body.len() == 1 { &second } else { &first })
        })
        .mount(&server)
        .await;
    let response = client(&server)
        .gql_request(vec![op("ClaimDrop"), op("Campaigns"), op("Inventory")])
        .await
        .unwrap();
    assert_eq!(response, json!([success, dashboard, inventory]));
    let sent = server.received_requests().await.unwrap();
    assert_eq!(sent.len(), 2);
    assert_eq!(
        sent[1].body_json::<Value>().unwrap(),
        json!([sent[0].body_json::<Value>().unwrap()[1]])
    );
}

#[tokio::test]
async fn optional_metadata_errors_do_not_delay_usable_campaigns() {
    let mut detail = drop_tests::campaign_data();
    detail["owner"] = Value::Null;
    detail["timeBasedDrops"][0]["benefitEdges"][0]["benefit"]["ownerOrganization"] = Value::Null;
    let response = json!([
        {"data":{"currentUser":{"dropCampaigns":[{"id":"campaign","status":"ACTIVE"}]}},"errors":[{"message":"service error"}]},
        {"data":{"user":{"dropCampaign":detail}},"errors":[{"message":"service error"}]}
    ]);
    let server = fixed(response.clone()).await;
    let operations = vec![
        op("Campaigns"),
        op("CampaignDetails").with_variables(json!({"dropID":"campaign"})),
    ];
    let result = timeout(
        Duration::from_secs(2),
        client(&server).gql_request(operations),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(result, response);
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

#[tokio::test]
async fn exhausted_read_reports_original_position_and_safe_diagnostics() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(|req: &Request| {
            let mut responses = vec![json!({
                "data":{"user":{"dropCampaign":{"id":"secret-id","timeBasedDrops":null}}},
                "errors":[{"message":"service error"}]
            })];
            if req.body_json::<Vec<Value>>().unwrap().len() == 2 {
                responses.insert(0, json!({"data":{"currentUser":{"dropCampaigns":[]}}}));
            }
            ResponseTemplate::new(200).set_body_json(responses)
        })
        .mount(&server)
        .await;
    let operations = vec![
        op("Campaigns"),
        op("CampaignDetails").with_variables(json!({"dropID":"secret-id"})),
    ];
    let message = client(&server)
        .gql_request(operations)
        .await
        .unwrap_err()
        .to_string();
    for field in [
        "DropCampaignDetails",
        "batch_index=1",
        "attempt=2",
        "elapsed_ms=",
        "service error",
    ] {
        assert!(message.contains(field), "{message}");
    }
    assert!(!message.contains("secret"));
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
}

#[tokio::test]
async fn permanent_errors_override_transient_errors_without_leaking_messages() {
    let server = fixed(json!([{
        "data":{"currentUser":{"dropCampaigns":[]}},
        "errors":[{"message":"service timeout"},{"message":"unauthorized secret"}]
    }]))
    .await;
    let err = timeout(
        Duration::from_secs(2),
        client(&server).gql_request(vec![op("Campaigns")]),
    )
    .await
    .unwrap()
    .unwrap_err();
    assert!(!err.to_string().contains("secret"));
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

#[tokio::test]
async fn rejects_truncated_batch_instead_of_unwrapping_it() {
    let server = fixed(json!([{"data":{"currentUser":{"dropCampaigns":[]}}}])).await;
    assert!(client(&server)
        .gql_request(vec![op("Campaigns"), op("Inventory")])
        .await
        .is_err());
}

#[tokio::test]
async fn claim_service_error_is_never_replayed() {
    let server = fixed(json!([service_error()])).await;
    let mut c = client(&server);
    let result = timeout(Duration::from_secs(2), c.gql_request(vec![op("ClaimDrop")]))
        .await
        .unwrap();
    assert!(result.is_err());
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

#[tokio::test]
async fn http_failure_does_not_replay_inline_mutation() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&server)
        .await;
    let mut c = client(&server);
    let result = timeout(
        Duration::from_secs(2),
        c.gql_request(vec![GQLOperation::new(
            "",
            "mutation SendEvents { secret }",
        )]),
    )
    .await
    .unwrap();
    assert!(result.is_err());
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

async fn assert_interruptible(state: State) {
    let server = MockServer::start().await;
    let requested = Arc::new(Notify::new());
    let ready = requested.clone();
    Mock::given(method("POST"))
        .respond_with(move |_: &Request| {
            ready.notify_one();
            ResponseTemplate::new(200).set_delay(Duration::from_secs(30))
        })
        .mount(&server)
        .await;
    let twitch = Arc::new(Mutex::new(client(&server)));
    drop_tests::watching(&twitch).await;
    {
        let mut c = twitch.lock().await;
        c.set_self_arc(twitch.clone()).await;
        c.inventory[0]
            .timed_drops
            .get_mut("expected")
            .unwrap()
            .base
            .update_claim("instance".into());
        c.change_state(state);
    }
    let states = TwitchClient::run_states(&twitch);
    tokio::pin!(states);
    tokio::select! {
        result=&mut states => panic!("state loop exited early: {result:?}"),
        _=requested.notified()=>{},
        _=tokio::time::sleep(Duration::from_secs(3))=> panic!("no request"),
    }
    {
        let c = twitch.try_lock().expect("network wait holds client lock");
        assert!(c.channels.contains_key(&7));
        c.change_state(State::Exit);
    }
    timeout(Duration::from_secs(1), states)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

#[tokio::test]
async fn inventory_wait_allows_shutdown() {
    assert_interruptible(State::InventoryFetch).await;
}
#[tokio::test]
async fn directory_wait_allows_shutdown() {
    assert_interruptible(State::ChannelsFetch).await;
}
#[tokio::test]
async fn claim_wait_allows_shutdown() {
    assert_interruptible(State::GamesUpdate).await;
}

#[tokio::test]
async fn campaign_chunk_keeps_successful_sibling_when_another_read_fails() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(|req: &Request| {
            let result: Vec<_> = req
                .body_json::<Vec<Value>>()
                .unwrap()
                .iter()
                .map(|op| {
                    if op["variables"]["dropID"] == "campaign" {
                        json!({"data":{"user":{"dropCampaign":drop_tests::campaign_data()}}})
                    } else {
                        service_error()
                    }
                })
                .collect();
            ResponseTemplate::new(200).set_body_json(result)
        })
        .mount(&server)
        .await;
    let data = client(&server)
        .fetch_campaigns(vec![
            ("campaign".into(), json!({"id":"campaign"})),
            ("other".into(), json!({"id":"other"})),
        ])
        .await
        .unwrap();
    assert_eq!(data["campaign"]["timeBasedDrops"][0]["id"], "expected");
    assert!(!data.contains_key("other"));
    let sent = server.received_requests().await.unwrap();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[1].body_json::<Vec<Value>>().unwrap().len(), 1);
}

#[tokio::test]
async fn server_error_nulls_only_the_reported_field() {
    let mut detail = drop_tests::campaign_data();
    detail["timeBasedDrops"][0]["benefitEdges"][0]["benefit"]["ownerOrganization"] =
        json!({"id":"bad"});
    let server=fixed(json!([{"data":{"user":{"dropCampaign":detail}},"errors":[{"message":"server error","path":["user","dropCampaign","timeBasedDrops",0,"benefitEdges",0,"benefit","ownerOrganization"]}]}])).await;
    let result = client(&server)
        .gql_request(vec![
            op("CampaignDetails").with_variables(json!({"dropID":"campaign"}))
        ])
        .await
        .unwrap();
    assert_eq!(
        result.pointer(
            "/data/user/dropCampaign/timeBasedDrops/0/benefitEdges/0/benefit/ownerOrganization"
        ),
        Some(&Value::Null)
    );
    assert_eq!(result["data"]["user"]["dropCampaign"]["id"], "campaign");
}

#[tokio::test(start_paused = true)]
async fn stalled_limiter_cannot_block_reads_indefinitely() {
    let server = MockServer::start().await;
    let mut c = client(&server);
    c.gql_limiter = Arc::new(RateLimiter::new(0, 1));
    let result = timeout(
        Duration::from_secs(26),
        c.gql_request(vec![op("Campaigns")]),
    )
    .await
    .unwrap();
    assert!(result.is_err());
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn missing_root_or_wrong_campaign_is_incomplete_even_without_errors() {
    let server = fixed(json!([
        {"data":{"currentUser":{}}},
        {"data":{"user":{"dropCampaign":drop_tests::campaign_data()}}},
        {"data":{"currentUser":{"inventory":{}}}}
    ]))
    .await;
    let operations = vec![
        op("Campaigns"),
        op("CampaignDetails").with_variables(json!({"dropID":"different"})),
        op("Inventory"),
    ];
    let result = client(&server).gql_request(operations).await;
    assert!(result.is_err());
    let sent = server.received_requests().await.unwrap();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[1].body_json::<Vec<Value>>().unwrap().len(), 3);
}

#[tokio::test]
async fn complete_session_and_playback_data_survive_optional_field_errors() {
    let response = json!([
        {"data":{"currentUser":{"dropCurrentSession":{"dropID":"d","currentMinutesWatched":4}}},"errors":[{"message":"service error"}]},
        {"data":{"streamPlaybackAccessToken":{"value":"private","signature":"signature"}},"errors":[{"message":"service error"}]}
    ]);
    let server = fixed(response.clone()).await;
    let result = client(&server)
        .gql_request(vec![op("CurrentDrop"), op("PlaybackAccessToken")])
        .await
        .unwrap();
    assert_eq!(result, response);
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

#[tokio::test]
async fn incomplete_timed_drop_or_acl_cannot_be_used_as_an_unrestricted_campaign() {
    let mut no_dates = drop_tests::campaign_data();
    no_dates["timeBasedDrops"][0]["startAt"] = Value::Null;
    let mut no_acl = drop_tests::campaign_data();
    no_acl["allow"] = Value::Null;
    let responses: Vec<_> = [no_dates, no_acl].into_iter().map(|detail| {
        json!({"data":{"user":{"dropCampaign":detail}},"errors":[{"message":"service error"}]})
    }).collect();
    let server = fixed(json!(responses)).await;
    let request = || op("CampaignDetails").with_variables(json!({"dropID":"campaign"}));
    assert!(client(&server)
        .gql_request(vec![request(), request()])
        .await
        .is_err());
    let sent = server.received_requests().await.unwrap();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[1].body_json::<Vec<Value>>().unwrap().len(), 2);
}

#[tokio::test]
async fn zero_progress_and_offline_nulls_are_valid_results() {
    let response = json!([
        {"data":{"currentUser":{"dropCurrentSession":null}}},
        {"data":{"user":{"id":"7","stream":null}}},
        {"data":{"currentUser":{"inventory":{"dropCampaignsInProgress":null,"gameEventDrops":[]}}}}
    ]);
    let server = fixed(response.clone()).await;
    let result = client(&server)
        .gql_request(vec![
            op("CurrentDrop"),
            op("GetStreamInfo"),
            op("Inventory"),
        ])
        .await
        .unwrap();
    assert_eq!(result, response);
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

#[tokio::test]
async fn gateway_errors_inside_http_success_preserve_complete_details() {
    let response = json!({"data":{"user":{"dropCampaign":drop_tests::campaign_data()}},"errors":[{"message":"502: Bad Gateway"}]});
    let server = fixed(json!([response])).await;
    let op = op("CampaignDetails").with_variables(json!({"dropID":"campaign"}));
    assert_eq!(
        client(&server).gql_request(vec![op]).await.unwrap(),
        response
    );
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

#[tokio::test]
async fn failed_claim_is_sent_once_per_eligible_drop() {
    let server = fixed(json!([{"error":"rejected","message":"secret"}])).await;
    let twitch = Arc::new(Mutex::new(client(&server)));
    drop_tests::watching(&twitch).await;
    {
        let mut c = twitch.lock().await;
        c.settings.write().set_exclude(["game".to_owned()].into());
        for (id, d) in &mut c.inventory[0].timed_drops {
            d.base.update_claim(id.clone());
        }
        c.change_state(State::GamesUpdate);
    }
    TwitchClient::advance_to_wait(&twitch).await.unwrap();
    let mut ids: Vec<_> = server
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .map(|req| {
            req.body_json::<Value>().unwrap()[0]["variables"]["input"]["dropInstanceID"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect();
    ids.sort();
    assert_eq!(ids, ["expected", "other"]);
}

#[tokio::test]
async fn single_stream_batch_updates_acl_channel() {
    let server = fixed(json!([{"data":{"user":{
        "id":"7","stream":{"id":1},"broadcastSettings":{"title":"Live"}
    }}}]))
    .await;
    let twitch = Arc::new(Mutex::new(client(&server)));
    let channel = Arc::new(Mutex::new(Channel::new(
        twitch.clone(),
        7,
        "stream".into(),
        None,
        true,
    )));
    let mut c = twitch.lock().await;
    c.set_self_arc(twitch.clone()).await;
    c.bulk_check_online(&mut [channel.clone()]).await.unwrap();
    assert!(channel.lock().await.online());
}

#[tokio::test]
async fn refresh_merges_concurrent_progress_without_losing_fresh_metadata() {
    let server = MockServer::start().await;
    let requested = Arc::new(Notify::new());
    let ready = requested.clone();
    Mock::given(method("POST"))
        .respond_with(move |req: &Request| {
            let mut campaign = drop_tests::campaign_data();
            campaign["name"] = json!("new title");
            campaign["timeBasedDrops"][1]["self"]["currentMinutesWatched"] = json!(2);
            if req.body_json::<Value>().unwrap()[0]["operationName"] == "Inventory" {
                ready.notify_one();
                let inventory = json!({"gameEventDrops":[],"dropCampaignsInProgress":[campaign]});
                ResponseTemplate::new(200)
                    .set_delay(Duration::from_millis(50))
                    .set_body_json(json!([{"data":{"currentUser":{"inventory":inventory}}}]))
            } else {
                ResponseTemplate::new(200)
                    .set_body_json(json!([{"data":{"currentUser":{"dropCampaigns":[]}}}]))
            }
        })
        .mount(&server)
        .await;
    let twitch = Arc::new(Mutex::new(client(&server)));
    drop_tests::watching(&twitch).await;
    twitch.lock().await.set_self_arc(twitch.clone()).await;
    let update = async {
        requested.notified().await;
        let event = json!({"type":"drop-progress","data":{"drop_id":"expected","current_progress_min":6,"required_progress_min":15}});
        TwitchClient::process_drops(&twitch, 42, &event)
            .await
            .unwrap();
    };
    let (result, ()) = tokio::join!(TwitchClient::refresh_inventory(&twitch), update);
    result.unwrap();
    let mut c = twitch.lock().await;
    assert_eq!(c.drops["expected"].real_current_minutes, 6);
    assert_eq!(c.inventory[0].name, "new title");
    assert_eq!(c.drops["other"].real_current_minutes, 6);
    TwitchClient::stop_maintenance(c.mnt_task.take().unwrap()).await;
}

#[tokio::test]
async fn unavailable_details_only_fall_back_to_displayable_expired_summaries() {
    let unavailable = json!({"errors":[{"message":"not found"}]});
    let server = fixed(json!([unavailable, unavailable, unavailable])).await;
    let expired = json!({
        "id":"past", "status":"EXPIRED", "name":"Winter",
        "game":{"id":"42", "displayName":"Example"},
        "startAt":"2026-01-01T00:00:00Z", "endAt":"2026-01-02T00:00:00Z"
    });
    let mut active = expired.clone();
    active["id"] = json!("live");
    active["status"] = json!("ACTIVE");
    let result = client(&server)
        .fetch_campaigns(vec![
            ("past".into(), expired.clone()),
            ("live".into(), active),
            (
                "missing".into(),
                json!({"id":"missing", "status":"EXPIRED"}),
            ),
        ])
        .await
        .unwrap();
    assert_eq!(result.len(), 1);
    assert_eq!(result["past"], expired);
}

#[tokio::test]
async fn refresh_keeps_expired_campaigns_from_inventory_and_dashboard() {
    let server = MockServer::start().await;
    let mut started = drop_tests::campaign_data();
    started["timeBasedDrops"][0]["self"]["isClaimed"] = json!(true);
    let mut unlinked = drop_tests::campaign_data();
    unlinked["id"] = json!("unlinked");
    unlinked["status"] = json!("EXPIRED");
    unlinked["self"]["isAccountConnected"] = json!(false);
    unlinked["timeBasedDrops"][0]["id"] = json!("unlinked-drop");
    let dashboard = json!([
        {"id":"campaign", "status":"EXPIRED"},
        {"id":"unlinked", "status":"EXPIRED"},
        {"id":"other", "status":"DISABLED"}
    ]);
    Mock::given(method("POST"))
        .respond_with(move |req: &Request| {
            let ops = req.body_json::<Vec<Value>>().unwrap();
            let data = match ops[0]["operationName"].as_str() {
                Some("Inventory") => json!({"currentUser":{"inventory":{
                    "dropCampaignsInProgress":[started], "gameEventDrops":[]
                }}}),
                Some("ViewerDropsDashboard") => json!({"currentUser":{"dropCampaigns":dashboard}}),
                Some("DropCampaignDetails") => {
                    assert_eq!(ops.len(), 1);
                    assert_eq!(ops[0]["variables"]["dropID"], "unlinked");
                    json!({"user":{"dropCampaign":unlinked}})
                }
                _ => return ResponseTemplate::new(400),
            };
            ResponseTemplate::new(200).set_body_json(json!([{"data":data}]))
        })
        .expect(3)
        .mount(&server)
        .await;
    let twitch = Arc::new(Mutex::new(client(&server).linked_only()));
    twitch.lock().await.set_self_arc(twitch.clone()).await;
    TwitchClient::refresh_inventory(&twitch).await.unwrap();
    let mut c = twitch.lock().await;
    assert_eq!(c.campaign_catalog().count(), 2);
    assert!(c.campaign_catalog().all(|campaign| !campaign.valid));
    assert_eq!(c.campaigns["campaign"].claimed_drops(), 1);
    assert!(!c.campaigns.contains_key("unlinked"));
    assert!(!c.drops.contains_key("unlinked-drop"));
    c.update_wanted_games();
    assert!(c.wanted_games.is_empty());
    TwitchClient::stop_maintenance(c.mnt_task.take().unwrap()).await;
    c.clear_inventory();
    c.self_arc.write().await.take();
}

#[tokio::test]
async fn refresh_shares_claim_history_but_respects_explicit_drop_state() {
    let server = MockServer::start().await;
    let campaigns = ["a", "b"].map(|id| {
        let mut campaign = drop_tests::campaign_data();
        campaign["id"] = json!(id);
        let drops = campaign["timeBasedDrops"].as_array_mut().unwrap();
        for drop in drops.iter_mut() {
            drop["id"] = json!(format!("{id}-{}", drop["id"].as_str().unwrap()));
            drop["benefitEdges"][0]["benefit"]["id"] = json!("reward");
        }
        drops[0].as_object_mut().unwrap().remove("self");
        drops[1]["self"]["isClaimed"] = json!(false);
        campaign
    });
    let inventory = json!({
        "gameEventDrops": [{"id":"reward","lastAwardedAt":chrono::Utc::now()}],
        "dropCampaignsInProgress": campaigns,
    });
    Mock::given(method("POST"))
        .respond_with(move |req: &Request| {
            let user = if req.body_json::<Value>().unwrap()[0]["operationName"] == "Inventory" {
                json!({"inventory": inventory})
            } else {
                json!({"dropCampaigns": []})
            };
            ResponseTemplate::new(200).set_body_json(json!([{"data":{"currentUser":user}}]))
        })
        .mount(&server)
        .await;
    let twitch = Arc::new(Mutex::new(client(&server)));
    twitch.lock().await.set_self_arc(twitch.clone()).await;
    TwitchClient::refresh_inventory(&twitch).await.unwrap();
    let mut c = twitch.lock().await;
    assert_eq!(c.inventory.len(), 2);
    let history = &c.inventory[0].claimed_benefits;
    // Both campaigns refer to the same award in the account's History tab.
    let claims = c.claim_history();
    assert_eq!(claims.len(), 1);
    assert_eq!(claims[0].game.as_deref(), Some("game"));
    assert_eq!(claims[0].reward, "chest");
    assert_eq!(claims[0].at, Some(history["reward"]));

    for campaign in c.inventory.iter().chain(c.campaigns.values()) {
        assert!(Arc::ptr_eq(history, &campaign.claimed_benefits));
        assert_eq!(campaign.claimed_drops(), 1);
        assert!(
            campaign.timed_drops[&format!("{}-expected", campaign.id)]
                .base
                .is_claimed
        );
    }
    TwitchClient::stop_maintenance(c.mnt_task.take().unwrap()).await;
    c.clear_inventory();
    c.self_arc.write().await.take();
}
