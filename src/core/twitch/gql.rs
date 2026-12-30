use super::{GQLOperation, GqlTransport, MinerError};
use anyhow::Result;
use serde_json::Value;
use std::time::Duration;
use tokio::time::{sleep, timeout, Instant};
use tracing::{debug, warn};

const ATTEMPTS: usize = 2;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const RETRY_DELAY: Duration = Duration::from_secs(1);

#[derive(Clone, Copy)]
enum Failure {
    Transient(&'static str),
    Permanent(&'static str),
    Http(reqwest::StatusCode),
}

impl Failure {
    fn retryable(self) -> bool {
        match self {
            Self::Transient(_) => true,
            Self::Permanent(_) => false,
            Self::Http(status) => status.is_server_error() || matches!(status.as_u16(), 408 | 429),
        }
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Transient(reason) | Self::Permanent(reason) => f.write_str(reason),
            Self::Http(status) => write!(f, "HTTP {status}"),
        }
    }
}

fn read_operation(op: &GQLOperation) -> bool {
    op.query.is_empty()
        && matches!(
            op.operation_name.as_str(),
            "Inventory"
                | "ViewerDropsDashboard"
                | "DropCampaignDetails"
                | "DropCurrentSessionContext"
                | "VideoPlayerStreamInfoOverlayChannel"
                | "DropsHighlightService_AvailableDrops"
                | "DirectoryPage_Game"
                | "DirectoryGameRedirect"
                | "ChannelPointsContext"
                | "PlaybackAccessToken"
                | "OnsiteNotifications_ListNotifications"
        )
}

fn valid_dates(item: &Value) -> bool {
    ["startAt", "endAt"].iter().all(|key| {
        item[key]
            .as_str()
            .is_some_and(|s| chrono::DateTime::parse_from_rfc3339(s).is_ok())
    })
}

pub(super) fn usable_summary(c: &Value) -> bool {
    c["id"].is_string()
        && c["status"].is_string()
        && crate::utils::Game::from_json(&c["game"]).is_some()
        && valid_dates(c)
}

pub(super) fn usable_campaign(c: &Value) -> bool {
    usable_summary(c)
        && c["self"]["isAccountConnected"].is_boolean()
        && c["allow"]
            .get("channels")
            .is_some_and(|v| v.is_null() || v.is_array())
        && c["timeBasedDrops"].as_array().is_some_and(|drops| {
            drops.iter().all(|drop| {
                drop["id"].is_string()
                    && valid_dates(drop)
                    && drop["requiredMinutesWatched"].is_i64()
                    && drop.get("benefitEdges").is_some_and(|edges| {
                        edges.is_null()
                            || edges
                                .as_array()
                                .is_some_and(|edges| edges.iter().all(|e| e["benefit"].is_object()))
                    })
            })
        })
}

fn usable_data(op: &GQLOperation, data: &Value, partial: bool) -> bool {
    let nullable = |value: &Value| !partial && value.is_null();
    match op.operation_name.as_str() {
        "ViewerDropsDashboard" => data["currentUser"]
            .get("dropCampaigns")
            .is_some_and(|list| {
                nullable(list)
                    || list.as_array().is_some_and(|items| {
                        items
                            .iter()
                            .all(|c| c["id"].is_string() && c["status"].is_string())
                    })
            }),
        "DropCampaignDetails" => data["user"].get("dropCampaign").is_some_and(|c| {
            nullable(c)
                || (usable_campaign(c)
                    && op
                        .variables
                        .as_ref()
                        .is_some_and(|v| v["dropID"] == c["id"]))
        }),
        "Inventory" => {
            let inventory = &data["currentUser"]["inventory"];
            inventory["gameEventDrops"].is_array()
                && inventory
                    .get("dropCampaignsInProgress")
                    .is_some_and(|list| {
                        nullable(list)
                            || list
                                .as_array()
                                .is_some_and(|items| items.iter().all(usable_campaign))
                    })
        }
        "DropCurrentSessionContext" => {
            data["currentUser"]
                .get("dropCurrentSession")
                .is_some_and(|session| {
                    nullable(session)
                        || (session["dropID"].is_string()
                            && session["currentMinutesWatched"].is_i64())
                })
        }
        "PlaybackAccessToken" => data
            .get("streamPlaybackAccessToken")
            .map_or(!partial, |token| {
                nullable(token) || (token["value"].is_string() && token["signature"].is_string())
            }),
        "VideoPlayerStreamInfoOverlayChannel" => data.get("user").is_some_and(|user| {
            nullable(user)
                || user.get("stream").is_some_and(|stream| {
                    nullable(stream)
                        || (!stream["id"].is_null() && user["broadcastSettings"].is_object())
                })
        }),
        "DropsHighlightService_AvailableDrops" => data["channel"]
            .get("viewerDropCampaigns")
            .is_some_and(|v| nullable(v) || v.is_array()),
        "DirectoryPage_Game" => data
            .get("game")
            .is_some_and(|game| nullable(game) || game["streams"]["edges"].is_array()),
        _ => !partial,
    }
}

fn inspect(op: &GQLOperation, response: &mut Value) -> Result<Option<Failure>, Failure> {
    if response.get("error").is_some() {
        return Err(Failure::Permanent("GraphQL error"));
    }
    let mut issue = None;
    if let Some(errors) = response.get("errors") {
        let errors = errors
            .as_array()
            .ok_or(Failure::Permanent("malformed errors"))?;
        let mut paths = Vec::new();
        for error in errors {
            let reason = match error["message"].as_str() {
                Some("service error") => "service error",
                Some("502: Bad Gateway" | "502 Bad Gateway") => "502 Bad Gateway",
                Some("server error") => {
                    if let Some(path) = error["path"].as_array() {
                        paths.push(path.clone());
                    }
                    "server error"
                }
                Some("PersistedQueryNotFound") => "PersistedQueryNotFound",
                Some("service timeout") => "service timeout",
                Some("request cancelled") => "request cancelled",
                Some("service unavailable") => "service unavailable",
                Some("context deadline exceeded") => "context deadline exceeded",
                _ => return Err(Failure::Permanent("GraphQL error")),
            };
            issue = Some(Failure::Transient(reason));
        }
        for path in paths {
            if path.is_empty() {
                continue;
            }
            let field = path.iter().fold(response.get_mut("data"), |value, key| {
                let value = value?;
                match key.as_str() {
                    Some(name) => value.get_mut(name),
                    None => value.get_mut(key.as_u64()? as usize),
                }
            });
            if let Some(field) = field {
                *field = Value::Null;
            }
        }
    }
    let data = &response["data"];
    if !data.is_object() || !usable_data(op, data, issue.is_some()) {
        return Err(issue.unwrap_or(Failure::Transient("incomplete data")));
    }
    Ok(issue)
}

impl GqlTransport {
    async fn post(&self, body: &[Value]) -> Result<Vec<Value>, Failure> {
        let _permit = self.limiter.acquire().await;
        let mut request = self.session.post(&self.endpoint);
        for (name, value) in &self.headers {
            request = request.header(name, value);
        }
        let response = request
            .json(body)
            .send()
            .await
            .map_err(|_| Failure::Transient("transport error"))?;
        if !response.status().is_success() {
            return Err(Failure::Http(response.status()));
        }
        let body_json = response
            .json::<Value>()
            .await
            .map_err(|_| Failure::Transient("invalid JSON"))?;
        match body_json {
            Value::Array(rows) if rows.len() == body.len() => Ok(rows),
            single @ Value::Object(_) if body.len() == 1 => Ok(vec![single]),
            _ => Err(Failure::Transient("batch length mismatch")),
        }
    }

    pub(super) async fn send_batch(&self, ops: Vec<GQLOperation>) -> Vec<Result<Value>> {
        let started = Instant::now();
        let mut pending: Vec<_> = (0..ops.len()).collect();
        let mut results: Vec<_> = (0..ops.len()).map(|_| None).collect();
        for attempt in 1..=ATTEMPTS {
            if pending.is_empty() {
                break;
            }
            if attempt > 1 {
                sleep(RETRY_DELAY).await;
            }
            let body: Vec<_> = pending.iter().map(|&index| ops[index].to_json()).collect();
            let mut rows = timeout(REQUEST_TIMEOUT, self.post(&body))
                .await
                .unwrap_or(Err(Failure::Transient("deadline exceeded")))
                .map(Vec::into_iter);
            let mut retry = Vec::new();
            for batch_index in pending {
                let op = &ops[batch_index];
                let read = read_operation(op);
                let operation = if read
                    || matches!(
                        op.operation_name.as_str(),
                        "DropsPage_ClaimDropRewards"
                            | "ClaimCommunityPoints"
                            | "OnsiteNotifications_View"
                            | "OnsiteNotifications_DeleteNotification"
                    ) {
                    op.operation_name.as_str()
                } else {
                    "inline_or_unknown"
                };
                let elapsed_ms = started.elapsed().as_millis() as u64;
                let outcome = match &mut rows {
                    Ok(values) => {
                        let mut response = values.next().expect("checked batch length");
                        inspect(op, &mut response).map(|issue| (response, issue))
                    }
                    Err(reason) => Err(*reason),
                };
                match outcome {
                    Ok((value, issue)) => {
                        if let Some(reason) = issue {
                            debug!(operation, batch_index, attempt, elapsed_ms, %reason, "Using partial GraphQL data");
                        } else {
                            debug!(
                                operation,
                                batch_index, attempt, elapsed_ms, "GraphQL request succeeded"
                            );
                        }
                        results[batch_index] = Some(Ok(value));
                    }
                    Err(reason) => {
                        let retrying = read && reason.retryable() && attempt < ATTEMPTS;
                        warn!(operation, batch_index, attempt, elapsed_ms, %reason, retrying, "GraphQL request failed");
                        if retrying {
                            retry.push(batch_index);
                        } else {
                            let message = format!(
                                "{operation} batch_index={batch_index} attempt={attempt} elapsed_ms={elapsed_ms}: {reason}"
                            );
                            results[batch_index] = Some(Err(MinerError::gql(message).into()));
                        }
                    }
                }
            }
            pending = retry;
        }
        results
            .into_iter()
            .map(|result| result.expect("all operations resolved"))
            .collect()
    }

    pub(super) async fn send(&self, ops: Vec<GQLOperation>) -> Result<Value> {
        let mut results = self.send_batch(ops).await.into_iter();
        if results.len() == 1 {
            return results.next().unwrap();
        }
        results.collect::<Result<Vec<_>>>().map(Value::Array)
    }
}
