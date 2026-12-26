use crate::core::inventory::{BaseDrop, DropsCampaign};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::HashMap, fs, path::PathBuf, sync::Arc};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Claim {
    id: String,
    pub game: Option<String>,
    pub reward: String,
    pub at: Option<DateTime<Utc>>,
    // An account link may belong to a publisher with multiple games.
    pub hint: Option<String>,
}

fn text(value: &Value) -> Option<&str> {
    value.as_str().map(str::trim).filter(|s| !s.is_empty())
}

fn game_name(value: &Value) -> Option<&str> {
    text(&value["displayName"]).or_else(|| text(&value["name"]))
}

fn game_hint(link: &str, links: &HashMap<&str, Option<&str>>) -> Option<String> {
    let url = url::Url::parse(link).ok()?;
    let domain = url.domain()?.trim_start_matches("www.");
    // Game-specific portals can outlive their listings in the campaign catalog.
    let title = match domain {
        "escapefromtarkov.com" => Some("Escape from Tarkov"),
        "twitch.lastepoch.com" => Some("Last Epoch"),
        "twitch.tv" | "help.twitch.tv" => return None,
        _ => links.get(link).copied().flatten(),
    };
    Some(match title {
        Some(name) => format!("{name} (inferred)"),
        None => format!("Unknown · {domain}"),
    })
}

impl Claim {
    pub(super) fn for_drop(game: &str, drop: &BaseDrop, at: Option<DateTime<Utc>>) -> Vec<Self> {
        let reward = |id: String, name: &str| Self {
            id,
            game: Some(game.to_owned()),
            reward: if name.trim().is_empty() {
                drop.name.clone()
            } else {
                name.to_owned()
            },
            at,
            hint: None,
        };
        let mut claims: Vec<_> = drop
            .benefits
            .iter()
            .filter(|b| !b.id.is_empty())
            .map(|b| reward(b.id.clone(), &b.name))
            .collect();
        if claims.is_empty() {
            claims.push(reward(
                format!("drop:{}", drop.id),
                &drop.rewards_text(", "),
            ));
        }
        claims
    }
}

pub(super) fn inventory_claims(
    awards: &[Value],
    summaries: &[Value],
    campaigns: &[DropsCampaign],
) -> Vec<Claim> {
    // Twitch often leaves game null on historical rewards. Prefer exact benefit
    // IDs, and only suggest a game for links shared by a single known title.
    let mut links = HashMap::new();
    for summary in summaries {
        if let (Some(link), Some(game)) = (
            text(&summary["accountLinkURL"]),
            game_name(&summary["game"]),
        ) {
            links
                .entry(link)
                .and_modify(|known| {
                    if *known != Some(game) {
                        *known = None;
                    }
                })
                .or_insert(Some(game));
        }
    }
    let mut benefits = HashMap::new();
    let mut claims = Vec::new();
    for campaign in campaigns {
        for drop in campaign.drops() {
            for benefit in &drop.base.benefits {
                benefits.insert(benefit.id.as_str(), (&campaign.game.name, &benefit.name));
            }
            if drop.base.is_claimed {
                claims.extend(Claim::for_drop(&campaign.game.name, &drop.base, None));
            }
        }
    }
    for award in awards {
        let Some(id) = text(&award["id"]) else {
            continue;
        };
        let benefit = benefits.get(id);
        let Some(reward) = text(&award["name"]).or_else(|| benefit.map(|(_, name)| name.as_str()))
        else {
            continue;
        };
        let game = game_name(&award["game"]).or_else(|| benefit.map(|(game, _)| game.as_str()));
        let hint = text(&award["requiredAccountLink"]).and_then(|link| game_hint(link, &links));
        claims.push(Claim {
            id: id.to_owned(),
            game: game.map(str::to_owned),
            reward: reward.to_owned(),
            at: text(&award["lastAwardedAt"]).and_then(crate::utils::timestamp),
            hint,
        });
    }
    claims
}

#[derive(Default)]
pub(super) struct History {
    pub rows: Arc<[Claim]>,
    path: Option<PathBuf>,
}

impl History {
    pub fn open(path: PathBuf) -> Self {
        let rows: Vec<Claim> = fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            rows: rows.into(),
            path: Some(path),
        }
    }

    // Twitch reports the most recent award per benefit ID. A refresh can
    // overlap a live claim, so never replace a known time with stale data.
    pub fn merge(&mut self, incoming: Vec<Claim>) {
        let mut by_id: HashMap<String, Claim> = HashMap::new();
        for mut claim in self.rows.iter().cloned().chain(incoming) {
            if let Some(old) = by_id.remove(&claim.id) {
                claim.game = claim.game.or(old.game);
                claim.at = claim.at.max(old.at);
                claim.hint = claim.hint.or(old.hint);
            }
            if claim.game.is_some() {
                claim.hint = None;
            }
            by_id.insert(claim.id.clone(), claim);
        }
        let mut rows: Vec<_> = by_id.into_values().collect();
        rows.sort_unstable_by(|a, b| b.at.cmp(&a.at).then_with(|| a.id.cmp(&b.id)));
        if rows == self.rows.as_ref() {
            return;
        }
        self.rows = rows.into();
        if let Some(path) = &self.path {
            let save = || -> std::io::Result<()> {
                if let Some(dir) = path.parent() {
                    fs::create_dir_all(dir)?;
                }
                crate::utils::write_private(path, &serde_json::to_vec(&self.rows.as_ref())?)
            };
            if let Err(error) = save() {
                tracing::warn!("Could not save claim history: {error}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_suggests_a_title_for_unambiguous_links() {
        let shared = "https://example.com/connect";
        let unique = "https://example.com/hat";
        let summaries = [
            json!({"accountLinkURL":shared, "game":{"displayName":"One"}}),
            json!({"accountLinkURL":shared, "game":{"displayName":"Two"}}),
            json!({"accountLinkURL":unique, "game":{"name":"Three"}}),
        ];
        let awards = [
            shared,
            unique,
            "https://www.escapefromtarkov.com/profile",
            "https://www.twitch.tv",
        ]
        .map(|link| json!({"id":link, "name":"Hat","requiredAccountLink":link}));
        let claims = inventory_claims(&awards, &summaries, &[]);
        assert!(claims.iter().all(|c| c.game.is_none() && c.at.is_none()));
        assert_eq!(claims[0].hint.as_deref(), Some("Unknown · example.com"));
        assert_eq!(claims[1].hint.as_deref(), Some("Three (inferred)"));
        assert_eq!(
            claims[2].hint.as_deref(),
            Some("Escape from Tarkov (inferred)")
        );
        assert_eq!(claims[3].hint, None);
    }

    #[test]
    fn refresh_preserves_confirmed_claims_across_restarts_without_duplicates() {
        let dir = std::env::temp_dir().join(format!("glosser-history-{}", rand::random::<u64>()));
        let path = dir.join("claims-42.json");
        let mut history = History::open(path.clone());
        let now = Utc::now();
        let live = Claim {
            id: "cape".into(),
            reward: "Cape".into(),
            game: Some("Example".into()),
            at: Some(now),
            hint: None,
        };
        history.merge(vec![live.clone()]);
        let mut reloaded = History::open(path.clone());
        assert_eq!(reloaded.rows, history.rows);
        assert!(History::open(dir.join("claims-43.json")).rows.is_empty());
        let awards = [
            json!({"id":"cape", "name":"Cape", "lastAwardedAt":now-chrono::Duration::hours(1)}),
            json!({"id":"other", "name":"Cape", "lastAwardedAt":"invalid"}),
        ];
        reloaded.merge(inventory_claims(&awards, &[], &[]));
        assert_eq!(reloaded.rows.len(), 2);
        assert_eq!(reloaded.rows[0], live);
        assert_eq!(reloaded.rows[1].at, None);
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
