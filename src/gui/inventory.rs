use crate::model::{Campaign, Dashboard, Reward};
use twitch_miner::core::twitch::Claim;

pub fn history_game(claim: &Claim) -> &str {
    claim
        .game
        .as_deref()
        .or(claim.hint.as_deref())
        .unwrap_or("Game unavailable")
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Filter {
    #[default]
    All,
    Linked,
    Upcoming,
    Expired,
    Completed,
}

impl Filter {
    pub const OPTIONS: [Self; 5] = [
        Self::All,
        Self::Linked,
        Self::Upcoming,
        Self::Expired,
        Self::Completed,
    ];

    fn matches(self, campaign: &Campaign) -> bool {
        match self {
            Self::All => campaign.has_pending_drops(),
            Self::Linked => {
                campaign.linked && campaign.status != "Expired" && campaign.has_pending_drops()
            }
            Self::Upcoming => campaign.status == "Upcoming" && campaign.has_pending_drops(),
            Self::Expired => campaign.status == "Expired",
            Self::Completed => campaign.is_completed(),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Linked => "Linked",
            Self::Upcoming => "Upcoming",
            Self::Expired => "Expired",
            Self::Completed => "Completed",
        }
    }
}

#[derive(Default)]
pub struct Inventory {
    snapshot: Option<Dashboard>,
    pub loading: bool,
    pub error: Option<&'static str>,
    filter: Filter,
    mining_campaign_id: Option<String>,
    pub selected: Option<String>,
    visible_indices: Vec<usize>,
    query: String,
    history_query: String,
    history_indices: Vec<usize>,
    excluded: std::collections::HashSet<String>,
}

fn sort_campaigns(campaigns: &mut [Campaign]) {
    campaigns.sort_unstable_by(|a, b| {
        (a.status == "Expired")
            .cmp(&(b.status == "Expired"))
            .then_with(|| a.ends_at.cmp(&b.ends_at))
            .then_with(|| {
                a.game
                    .chars()
                    .flat_map(char::to_lowercase)
                    .cmp(b.game.chars().flat_map(char::to_lowercase))
            })
            .then_with(|| a.id.cmp(&b.id))
    });
}

impl Inventory {
    pub fn tick(&mut self, now: chrono::DateTime<chrono::Utc>) -> bool {
        let Some(snapshot) = &mut self.snapshot else {
            return false;
        };
        let mut changed = false;
        let mut expired = false;
        for c in &mut snapshot.campaigns {
            if c.status == "Expired" {
                continue;
            }
            if now >= c.ends_at {
                c.status = "Expired".into();
                expired = true;
            } else if c.status == "Upcoming" && now >= c.starts_at {
                c.status = "Active".into();
            } else {
                continue;
            }
            changed = true;
        }
        if expired {
            sort_campaigns(&mut snapshot.campaigns);
        }
        if changed {
            self.rebuild_visible();
        }
        changed
    }

    pub fn finish(&mut self, result: Result<Dashboard, &'static str>) {
        self.loading = false;
        match result {
            Err(message) => self.error = Some(message),
            Ok(mut snapshot) => {
                self.error = None;
                sort_campaigns(&mut snapshot.campaigns);
                let history_changed = self
                    .snapshot
                    .as_ref()
                    .is_none_or(|old| !std::sync::Arc::ptr_eq(&old.history, &snapshot.history));
                self.snapshot = Some(snapshot);
                if history_changed {
                    self.filter_history();
                }
                self.rebuild_visible();
            }
        }
    }

    pub fn update_mining(&mut self, campaign_id: Option<&str>, snapshot: Option<Dashboard>) {
        let switched = self.mining_campaign_id.as_deref() != campaign_id;
        if switched {
            self.mining_campaign_id = campaign_id.map(str::to_owned);
        }
        if let Some(snapshot) = snapshot {
            self.finish(Ok(snapshot));
        } else if switched && self.filter == Filter::Linked {
            // The miner can change campaigns without fetching a new inventory.
            self.rebuild_visible();
        }
    }

    pub fn set_exclusions(&mut self, excluded: &std::collections::HashSet<String>) {
        self.excluded.clone_from(excluded);
        self.rebuild_visible();
    }

    pub fn snapshot(&self) -> Option<&Dashboard> {
        self.snapshot.as_ref()
    }

    pub fn history(&self) -> &[Claim] {
        self.snapshot().map_or(&[], |data| &data.history)
    }

    pub fn history_indices(&self) -> &[usize] {
        &self.history_indices
    }

    pub fn search_history(&mut self, text: &str) {
        self.history_query = text.trim().to_lowercase();
        self.filter_history();
    }

    fn filter_history(&mut self) {
        let query = &self.history_query;
        self.history_indices.clear();
        let Some(data) = &self.snapshot else { return };
        for (index, claim) in data.history.iter().enumerate() {
            if query.is_empty()
                || history_game(claim).to_lowercase().contains(query)
                || claim.reward.to_lowercase().contains(query)
            {
                self.history_indices.push(index);
            }
        }
    }

    pub fn filter(&self) -> Filter {
        self.filter
    }

    pub fn has_filters(&self) -> bool {
        self.filter != Filter::All || !self.query.is_empty()
    }

    pub fn clear_filters(&mut self) {
        self.query.clear();
        self.change_filter(Filter::All);
    }

    pub fn reveal(&mut self, id: &str) {
        let Some(campaign) = self
            .snapshot()
            .and_then(|s| s.campaigns.iter().find(|c| c.id == id))
        else {
            return;
        };
        let filter = if campaign.is_completed() {
            Filter::Completed
        } else if campaign.status == "Expired" {
            Filter::Expired
        } else {
            Filter::All
        };
        self.query.clear();
        self.selected = Some(id.to_owned());
        self.change_filter(filter);
    }

    // The session header follows Linked regardless of the current tab or search.
    pub fn linked_counts(&self) -> Option<(usize, usize)> {
        let mut active = 0;
        let mut upcoming = 0;
        for campaign in &self.snapshot()?.campaigns {
            if !Filter::Linked.matches(campaign) || self.excluded.contains(&campaign.game) {
                continue;
            }
            if campaign.status == "Upcoming" {
                upcoming += 1;
            } else {
                active += 1;
            }
        }
        Some((active, upcoming))
    }

    pub fn visible(&self) -> impl ExactSizeIterator<Item = &Campaign> {
        let campaigns = self.snapshot().map_or(&[][..], |s| s.campaigns.as_slice());
        self.visible_indices.iter().map(move |&i| &campaigns[i])
    }

    pub fn search(&mut self, text: &str) {
        self.query = text.trim().to_lowercase();
        self.rebuild_visible();
    }

    pub fn change_filter(&mut self, filter: Filter) {
        self.filter = filter;
        self.rebuild_visible();
    }

    // Refresh the indices whenever the snapshot, its order or a filter changes.
    // Rendering and scrolling can then share one search without cloning campaigns.
    fn rebuild_visible(&mut self) {
        self.visible_indices.clear();
        let pinned = self
            .mining_campaign_id
            .as_ref()
            .filter(|_| self.filter == Filter::Linked);
        if let Some(snapshot) = &self.snapshot {
            for (index, campaign) in snapshot.campaigns.iter().enumerate() {
                if !self.excluded.contains(&campaign.game)
                    && self.filter.matches(campaign)
                    && (self.query.is_empty()
                        || campaign.name.to_lowercase().contains(&self.query)
                        || campaign.game.to_lowercase().contains(&self.query)
                        || campaign
                            .drops
                            .iter()
                            .any(|reward| reward.name.to_lowercase().contains(&self.query)))
                {
                    if pinned == Some(&campaign.id) {
                        self.visible_indices.insert(0, index);
                    } else {
                        self.visible_indices.push(index);
                    }
                }
            }
        }
        if !self.visible().any(|c| self.is_selected(c)) {
            let first = self.visible().next().map(|c| c.id.clone());
            self.selected = first;
        }
    }

    pub fn is_selected(&self, campaign: &Campaign) -> bool {
        self.selected.as_ref() == Some(&campaign.id)
    }
}

pub fn progress(reward: &Reward) -> f32 {
    if reward.claimed || reward.claimable {
        1.
    } else if reward.required > 0 {
        reward.minutes.clamp(0, reward.required) as f32 / reward.required as f32
    } else {
        0.
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reward() -> Reward {
        Reward {
            id: "r1".into(),
            name: "Golden Cape".into(),
            images: vec![],
            minutes: 15,
            estimated: false,
            required: 60,
            claimed: false,
            claimable: false,
            ..Default::default()
        }
    }

    fn campaign(game: &str, status: &str) -> Campaign {
        Campaign {
            id: game.into(),
            name: format!("{game} Invitational"),
            game: game.into(),
            cover: None,
            status: status.into(),
            linked: true,
            link_url: String::new(),
            starts_at: chrono::DateTime::<chrono::Utc>::MIN_UTC,
            ends_at: chrono::DateTime::<chrono::Utc>::MAX_UTC,
            drops: vec![reward()],
        }
    }

    fn snapshot() -> Dashboard {
        Dashboard {
            campaigns: vec![campaign("A", "Upcoming"), campaign("B", "Active")],
            history: Default::default(),
            updated_at: "12:15".into(),
        }
    }

    fn ids(state: &Inventory) -> Vec<&str> {
        state.visible().map(|c| c.id.as_str()).collect()
    }

    #[test]
    fn campaigns_use_deadlines_across_games_then_case_insensitive_game_and_id() {
        let mut state = Inventory::default();
        let now = chrono::DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        let entry = |id: &str, game: &str, hours| Campaign {
            id: id.into(),
            starts_at: now,
            ends_at: now + chrono::Duration::hours(hours),
            ..campaign(game, "Active")
        };
        let mut data = Dashboard {
            campaigns: vec![
                entry("raiders", "ARC Raiders", 96),
                entry("tarkov-b", "Escape from Tarkov", 21),
                entry("hitman", "HITMAN", 96),
                entry("tarkov-a", "escape from tarkov", 21),
            ],
            ..snapshot()
        };
        state.finish(Ok(data.clone()));
        state.change_filter(Filter::Linked);
        assert_eq!(ids(&state), ["tarkov-a", "tarkov-b", "raiders", "hitman"]);
        assert_eq!(state.selected.as_deref(), Some("tarkov-a"));

        state.search("tarkov");
        assert_eq!(ids(&state), ["tarkov-a", "tarkov-b"]);
        state.selected = Some("tarkov-b".into());
        state.clear_filters();
        assert!(!state.has_filters());
        data.campaigns[0].ends_at = now + chrono::Duration::hours(1);
        data.campaigns.reverse();
        state.finish(Ok(data));
        assert_eq!(ids(&state), ["raiders", "tarkov-a", "tarkov-b", "hitman"]);
        assert_eq!(state.selected.as_deref(), Some("tarkov-b"));
    }

    #[test]
    fn mining_respects_exclusions_and_final_claims_in_linked() {
        let now = chrono::DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        let mut data = snapshot();
        data.campaigns[0].starts_at = now;
        data.campaigns[0].ends_at = now + chrono::Duration::hours(1);
        data.campaigns[1].ends_at = now + chrono::Duration::hours(2);
        let mut state = Inventory::default();
        state.change_filter(Filter::Linked);
        state.update_mining(Some("B"), Some(data.clone()));
        assert_eq!(ids(&state), ["B", "A"]);
        state.set_exclusions(&["B".into()].into());
        assert_eq!(ids(&state), ["A"]);
        state.set_exclusions(&Default::default());
        assert_eq!(ids(&state), ["B", "A"]);

        data.campaigns[1].drops[0].claimed = true;
        state.update_mining(Some("B"), Some(data));
        assert_eq!(ids(&state), ["A"]);
        state.change_filter(Filter::Completed);
        assert_eq!(ids(&state), ["B"]);
    }

    #[test]
    fn expired_campaigns_stay_last_across_games_and_drop_out_of_linked_on_tick() {
        let now = chrono::DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        let entry = |id: &str, game: &str, status, hours| Campaign {
            id: id.into(),
            starts_at: now + chrono::Duration::hours(if status == "Upcoming" { 2 } else { -3 }),
            ends_at: now + chrono::Duration::hours(hours),
            ..campaign(game, status)
        };
        let mut state = Inventory::default();
        state.finish(Ok(Dashboard {
            campaigns: vec![
                entry("past", "Escape from Tarkov", "Expired", -1),
                entry("later", "ARC Raiders", "Active", 4),
                entry("warframe", "Warframe", "Active", 10),
                entry("soon", "Escape from Tarkov", "Active", 1),
                entry("next", "Rise Online World", "Upcoming", 3),
            ],
            ..snapshot()
        }));
        assert_eq!(ids(&state), ["soon", "next", "later", "warframe", "past"]);
        assert_eq!(state.selected.as_deref(), Some("soon"));

        state.change_filter(Filter::Linked);
        state.update_mining(Some("soon"), None);
        assert_eq!(ids(&state), ["soon", "next", "later", "warframe"]);
        assert_eq!(state.linked_counts(), Some((3, 1)));
        assert!(state.tick(now + chrono::Duration::hours(1)));
        assert_eq!(ids(&state), ["next", "later", "warframe"]);
        assert_eq!(state.selected.as_deref(), Some("next"));
        assert_eq!(state.linked_counts(), Some((2, 1)));

        state.change_filter(Filter::All);
        assert_eq!(ids(&state), ["next", "later", "warframe", "past", "soon"]);
        assert_eq!(state.selected.as_deref(), Some("next"));

        state.change_filter(Filter::Expired);
        assert_eq!(ids(&state), ["past", "soon"]);
        assert_eq!(state.selected.as_deref(), Some("past"));
    }

    #[test]
    fn history_search_matches_games_and_drops_independently_of_campaigns() {
        let mut state = Inventory::default();
        let mut data = snapshot();
        let claims: Vec<Claim> = serde_json::from_value(serde_json::json!([
            {"id":"1", "game":"Albion Online", "reward":"Golden Chest"},
            {"id":"2", "hint":"Last Epoch (inferred)", "reward":"Cape"},
            {"id":"3", "reward":"Silver Chest"}
        ]))
        .unwrap();
        data.history = claims.into();
        state.finish(Ok(data.clone()));
        state.search("no such campaign");
        assert_eq!(state.history_indices(), [0, 1, 2]);
        state.search_history("  ALBiOn  ");
        assert_eq!(state.history_indices(), [0]);
        state.search_history("epoch");
        assert_eq!(state.history_indices(), [1]);
        state.search_history("CHEst");
        assert_eq!(state.history_indices(), [0, 2]);
        state.search_history("no such reward");
        assert!(state.history_indices().is_empty());
        state.search_history("  ");
        assert_eq!(state.history_indices(), [0, 1, 2]);
        assert_eq!(state.visible().len(), 0);

        state.search_history("cape");
        data.history = vec![data.history[1].clone()].into();
        state.finish(Ok(data));
        assert_eq!(state.history_indices(), [0]);
    }

    #[test]
    fn clock_updates_filters_and_selection_without_fetching_inventory() {
        let now = chrono::Utc::now();
        let mut state = Inventory::default();
        let mut data = snapshot();
        data.campaigns[0].starts_at = now;
        data.campaigns[1].ends_at = now;
        data.campaigns.push(campaign("C", "Expired"));
        state.finish(Ok(data));
        state.change_filter(Filter::Upcoming);
        assert_eq!(state.selected.as_deref(), Some("A"));
        assert!(!state.tick(now - chrono::Duration::seconds(1)));
        assert!(state.tick(now));
        assert!(state.selected.is_none());
        state.change_filter(Filter::All);
        assert_eq!(state.selected.as_deref(), Some("A"));
        assert_eq!(state.visible().next().unwrap().status, "Active");
        state.change_filter(Filter::Expired);
        assert_eq!(state.visible().count(), 2);
        assert_eq!(state.selected.as_deref(), Some("B"));
        assert!(!state.tick(now));
    }

    #[test]
    fn unlinked_accounts_fall_back_to_inventory_without_a_usable_web_link() {
        let mut item = campaign("A", "Active");
        item.linked = false;
        for value in [
            "",
            "not a URL",
            "/connect",
            "file:///tmp/connect",
            "javascript:alert(1)",
            "http://accounts.example.com/connect",
            "https://name:password@accounts.example.com/connect",
            "https://127.0.0.1/connect",
            "https://localhost/connect",
            "https://account.localhost./connect",
            "https://./connect",
            "https://accounts.example.com:8080/connect",
        ] {
            item.link_url = value.into();
            assert_eq!(
                item.account_link().unwrap().as_str(),
                "https://www.twitch.tv/drops/inventory"
            );
        }
    }

    #[test]
    fn ready_reward_without_a_watch_target_stays_visible_for_manual_collection() {
        let mut state = Inventory::default();
        let mut data = snapshot();
        let ready = &mut data.campaigns[1].drops[0];
        ready.required = 0;
        ready.claimable = true;
        state.finish(Ok(data));
        assert!(state.visible().any(|campaign| campaign.id == "B"));
    }

    #[test]
    fn final_claim_moves_campaign_from_all_to_completed_tab() {
        let mut state = Inventory::default();
        let mut data = snapshot();
        data.campaigns[1].drops[0].claimable = true;
        data.campaigns[1].drops.push(Reward {
            required: 0,
            ..reward()
        });
        state.finish(Ok(data.clone()));
        state.selected = Some("B".into());
        assert_eq!(state.linked_counts(), Some((1, 1)));
        data.campaigns[1].drops[0].claimed = true;
        data.campaigns[1].drops[0].claimable = false;
        state.finish(Ok(data));
        assert_eq!(state.selected.as_deref(), Some("A"));
        state.search("B Invitational");
        assert_eq!(state.visible().count(), 0);
        state.change_filter(Filter::Completed);
        assert_eq!(ids(&state), ["B"]);
        assert_eq!(state.selected.as_deref(), Some("B"));
        assert_eq!(state.linked_counts(), Some((0, 1)));
        state.change_filter(Filter::All);
        assert!(state.selected.is_none());
    }

    #[test]
    fn expired_includes_unlinked_completed_and_empty_campaigns_with_search_and_exclusions() {
        let mut past = campaign("Past", "Expired");
        past.linked = false;
        let mut done = campaign("Done", "Expired");
        done.drops[0].claimed = true;
        let mut empty = campaign("Empty", "Expired");
        empty.drops.clear();
        let mut data = snapshot();
        data.campaigns.extend([past, done, empty]);

        let mut state = Inventory::default();
        state.finish(Ok(data));
        state.change_filter(Filter::Expired);
        assert_eq!(ids(&state), ["Done", "Empty", "Past"]);
        state.search("empty");
        assert_eq!(ids(&state), ["Empty"]);
        state.set_exclusions(&["Empty".into()].into());
        assert!(state.selected.is_none());
        state.search("");
        assert_eq!(ids(&state), ["Done", "Past"]);
        state.change_filter(Filter::Completed);
        assert_eq!(ids(&state), ["Done"]);
    }

    #[test]
    fn completed_requires_a_claim_and_no_pending_or_claimable_drops() {
        let mut data = snapshot();
        let mut done = campaign("Done", "Active");
        done.linked = false;
        done.drops[0].claimed = true;
        let mut ready = campaign("Ready", "Active");
        ready.drops[0].claimed = true;
        ready.drops.push(Reward {
            id: "ready".into(),
            required: 0,
            claimable: true,
            ..reward()
        });
        let mut unknown = campaign("Unknown", "Active");
        unknown.drops[0].required = 0;
        let mut empty = campaign("Empty", "Active");
        empty.drops.clear();
        data.campaigns.extend([done, ready, unknown, empty]);

        let mut state = Inventory::default();
        state.finish(Ok(data));
        state.change_filter(Filter::Linked);
        assert_eq!(ids(&state), ["A", "B", "Ready"]);
        state.change_filter(Filter::Completed);
        assert_eq!(ids(&state), ["Done"]);
        state.search("missing");
        assert!(state.selected.is_none());
        state.clear_filters();
        assert_eq!(ids(&state), ["A", "B", "Ready"]);
    }

    #[test]
    fn all_campaigns_include_unlinked_games_and_searchable_rewards() {
        let mut state = Inventory::default();
        let mut data = snapshot();
        data.campaigns[1].linked = false;
        data.campaigns[1].drops[0].name = "Silver Boots".into();
        state.finish(Ok(data));
        assert_eq!(state.visible().count(), 2);
        assert_eq!(state.selected.as_deref(), Some("A"));
        state.search("silver boots");
        assert_eq!(state.visible().count(), 1);
        assert!(!state.visible().next().unwrap().linked);
        state.change_filter(Filter::Linked);
        assert!(state.selected.is_none());
        state.change_filter(Filter::All);
        assert_eq!(state.selected.as_deref(), Some("B"));
    }

    #[test]
    fn linked_keeps_upcoming_excludes_expired_and_reselects_after_unlinking() {
        let mut state = Inventory::default();
        let mut data = snapshot();
        data.campaigns.push(campaign("C", "Expired"));
        for (game, status) in [("D", "Upcoming"), ("E", "Expired")] {
            data.campaigns.push(Campaign {
                linked: false,
                ..campaign(game, status)
            });
        }
        state.finish(Ok(data.clone()));
        assert_eq!(ids(&state), ["A", "B", "D", "C", "E"]);
        state.change_filter(Filter::Linked);
        assert_eq!(ids(&state), ["A", "B"]);
        state.selected = Some("B".into());
        data.campaigns[1].linked = false;
        state.finish(Ok(data));
        assert_eq!(state.selected.as_deref(), Some("A"));
        state.change_filter(Filter::Upcoming);
        assert_eq!(ids(&state), ["A", "D"]);
        state.change_filter(Filter::Expired);
        assert_eq!(ids(&state), ["C", "E"]);
    }

    #[test]
    fn excluding_a_game_moves_selection_and_restoring_it_needs_no_refresh() {
        let mut state = Inventory::default();
        state.finish(Ok(snapshot()));
        state.selected = Some("B".into());
        state.set_exclusions(&["B".into()].into());
        assert_eq!(state.linked_counts(), Some((0, 1)));
        assert_eq!(state.selected.as_deref(), Some("A"));
        state.change_filter(Filter::Linked);
        state.search("B Invitational");
        assert_eq!(state.visible().count(), 0);
        state.set_exclusions(&Default::default());
        assert_eq!(state.selected.as_deref(), Some("B"));
    }

    #[test]
    fn filter_and_search_keep_a_visible_selection() {
        let mut state = Inventory::default();
        state.finish(Ok(snapshot()));
        state.selected = Some("B".into());
        state.search("  gOlDeN  ");
        assert_eq!(state.visible().count(), 2);
        assert_eq!(state.selected.as_deref(), Some("B"));
        state.change_filter(Filter::Upcoming);
        assert_eq!(state.selected.as_deref(), Some("A"));
        state.search("B invitational");
        assert!(state.selected.is_none());
        state.change_filter(Filter::All);
        assert_eq!(state.selected.as_deref(), Some("B"));
    }

    #[test]
    fn search_tracks_reordered_rows_and_replacement_snapshots() {
        let mut state = Inventory::default();
        let now = chrono::Utc::now();
        let mut data = snapshot();
        data.campaigns[0].starts_at = now;
        data.campaigns[0].drops[0].name = "Émeraude".into();
        data.campaigns[1].ends_at = now;
        state.search("émer");
        state.finish(Ok(data.clone()));
        assert_eq!(state.visible().next().unwrap().id, "A");
        assert!(state.tick(now));
        assert_eq!(state.visible().next().unwrap().id, "A");
        assert_eq!(state.selected.as_deref(), Some("A"));

        state.finish(Err("Offline"));
        assert_eq!(state.visible().len(), 1);
        data.campaigns.remove(0);
        state.finish(Ok(data));
        assert_eq!(state.visible().len(), 0);
        assert!(state.selected.is_none());
        state.search("");
        assert_eq!(state.visible().next().unwrap().id, "B");
    }

    #[test]
    fn missing_session_shows_sign_in_instructions_until_retry_succeeds() {
        let mut state = Inventory::default();
        let hint = "Run twitch-miner auth to sign in.";
        state.finish(Err(hint));
        assert_eq!(state.error, Some(hint));
        assert!(state.snapshot.is_none());
        state.finish(Ok(snapshot()));
        assert!(state.error.is_none());
    }

    #[test]
    fn refresh_preserves_selection_by_id_and_keeps_last_good_data_on_error() {
        let mut state = Inventory::default();
        state.finish(Ok(snapshot()));
        state.selected = Some("A".into());
        state.finish(Err("Could not refresh inventory."));
        assert!(state.error.is_some());
        assert_eq!(state.visible().count(), 2);
        state.finish(Ok(snapshot()));
        assert!(state.error.is_none());
        assert_eq!(state.selected.as_deref(), Some("A"));
        let mut changed = snapshot();
        changed.campaigns.remove(0);
        state.finish(Ok(changed));
        assert_eq!(state.selected.as_deref(), Some("B"));
    }

    #[test]
    fn progress_handles_missing_and_inconsistent_times() {
        let mut drop = reward();
        assert_eq!(progress(&drop), 0.25);
        drop.minutes = -1;
        assert_eq!(progress(&drop), 0.);
        drop.minutes = 120;
        assert_eq!(progress(&drop), 1.);
        drop.required = 0;
        assert_eq!(progress(&drop), 0.);
        drop.claimable = true;
        assert_eq!(progress(&drop), 1.);
        drop.claimable = false;
        drop.claimed = true;
        assert_eq!(progress(&drop), 1.);
    }
}
