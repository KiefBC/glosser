use crate::inventory::Inventory;
use twitch_miner::{constants::PriorityMode, settings::Settings};

pub struct Editor {
    pub draft: Settings,
    pub error: Option<&'static str>,
}

pub fn mode_label(mode: PriorityMode) -> &'static str {
    match mode {
        PriorityMode::EndingSoonest => "Ending soonest",
        PriorityMode::PriorityOnly => "Priority only",
        PriorityMode::LowAvblFirst => "Low availability first",
    }
}

pub fn games<'a>(settings: &Settings, inventory: &'a Inventory) -> Vec<&'a str> {
    let mut games: Vec<_> = inventory
        .snapshot
        .iter()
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
        return Err("Add a linked game in Priorities to start mining");
    }
    Ok(())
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
    fn ranks_unique_linked_games_and_preserves_unavailable_preferences() {
        let mut inventory = Inventory::default();
        let campaign = |game: &str, status: &str, linked| Campaign {
            id: game.into(),
            name: game.into(),
            game: game.into(),
            status: status.into(),
            linked,
            ends_at: String::new(),
            drops: vec![],
        };
        inventory.finish(Ok(Dashboard {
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
