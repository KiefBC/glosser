use crate::inventory::Inventory;
use twitch_miner::{constants::PriorityMode, settings::Settings};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Section {
    General,
    Priorities,
    Exclusions,
}

pub struct Editor {
    pub section: Section,
    pub draft: Settings,
    pub error: Option<&'static str>,
}

pub const MODES: [PriorityMode; 3] = [
    PriorityMode::EndingSoonest,
    PriorityMode::PriorityOnly,
    PriorityMode::LowAvblFirst,
];

pub fn mode_label(mode: PriorityMode) -> &'static str {
    match mode {
        PriorityMode::EndingSoonest => "Ending soonest",
        PriorityMode::PriorityOnly => "Priority only",
        PriorityMode::LowAvblFirst => "Low availability first",
    }
}

pub fn changed(current: &Settings, draft: &Settings) -> bool {
    current.priority_mode() != draft.priority_mode()
        || current.priority() != draft.priority()
        || current.exclude() != draft.exclude()
}

pub fn games<'a>(settings: &Settings, inventory: &'a Inventory) -> Vec<&'a str> {
    let mut games: Vec<_> = inventory
        .snapshot()
        .into_iter()
        .flat_map(|s| &s.campaigns)
        .filter(|c| {
            c.linked
                && c.status != "Expired"
                && !c.game.trim().is_empty()
                && !settings.is_excluded(&c.game)
        })
        .map(|c| c.game.as_str())
        .collect();
    games.sort_unstable();
    games.dedup();
    games.sort_by_key(|game| {
        settings
            .priority()
            .iter()
            .position(|g| g == game)
            .unwrap_or(usize::MAX)
    });
    games
}

pub fn validate(settings: &Settings, inventory: &Inventory) -> Result<(), &'static str> {
    let games = games(settings, inventory);
    if games.is_empty() {
        return Err("No active or upcoming linked games available");
    }
    if settings.priority_mode() == PriorityMode::PriorityOnly
        && !settings
            .priority()
            .iter()
            .any(|g| games.contains(&g.as_str()))
    {
        return Err("Add a linked game in Settings → Priorities to use Priority only.");
    }
    Ok(())
}

pub fn proxy_value(text: &str) -> Result<Option<String>, &'static str> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    if let Ok(url) = url::Url::parse(text) {
        if matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some()
            && url.path() == "/"
            && url.query().is_none()
            && url.fragment().is_none()
        {
            return Ok(Some(text.into()));
        }
    }
    Err("Enter an HTTP or HTTPS proxy, or clear the field.")
}

pub fn swap(settings: &mut Settings, game: &str, neighbor: &str) {
    let mut priorities = settings.priority().to_vec();
    let index = |name: &str| priorities.iter().position(|g| g == name);
    if let (Some(a), Some(b)) = (index(game), index(neighbor)) {
        priorities.swap(a, b);
        settings.set_priority(priorities);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Campaign, Dashboard};

    #[test]
    fn proxy_requires_an_http_host_and_can_be_cleared() {
        assert_eq!(proxy_value("  ").unwrap(), None);
        assert_eq!(
            proxy_value(" https://example.com:8888 ")
                .unwrap()
                .as_deref(),
            Some("https://example.com:8888")
        );
        for invalid in [
            "file:///tmp",
            "localhost:80",
            "http://",
            "http://example.com/a",
            "http://host:bad",
        ] {
            assert!(proxy_value(invalid).is_err());
        }
    }

    #[test]
    fn ranks_unique_linked_games_and_preserves_unavailable_preferences() {
        let mut inventory = Inventory::default();
        let campaign = |game: &str, status: &str, linked| Campaign {
            id: game.into(),
            name: game.into(),
            game: game.into(),
            cover: None,
            status: status.into(),
            linked,
            link_url: String::new(),
            starts_at: chrono::DateTime::<chrono::Utc>::MIN_UTC,
            ends_at: chrono::DateTime::<chrono::Utc>::MAX_UTC,
            drops: vec![],
        };
        inventory.finish(Ok(Dashboard {
            history: Default::default(),
            updated_at: String::new(),
            campaigns: vec![
                campaign("A", "Upcoming", true),
                campaign("B", "Active", true),
                campaign("B", "Active", true),
                campaign("C", "Expired", true),
                campaign("D", "Active", false),
                campaign("E", "Active", true),
            ],
        }));
        let mut settings = Settings::load();
        settings.set_priority(vec!["B".into(), "D".into()]);
        settings.set_exclude(["E".to_owned()].into());
        inventory.search("nothing");
        assert_eq!(games(&settings, &inventory), ["B", "A"]);
        settings.add_to_priority("A".into());
        swap(&mut settings, "A", "B");
        assert_eq!(games(&settings, &inventory), ["A", "B"]);
        assert_eq!(settings.priority(), ["A", "D", "B"]);
        settings.remove_from_priority("A");
        assert_eq!(games(&settings, &inventory), ["B", "A"]);
    }
}
