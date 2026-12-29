use super::{ChannelRow, Monitor};
use std::cmp::Ordering;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ChannelColumn {
    Channel,
    Game,
    Viewers,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Ascending,
    Descending,
}

impl Monitor {
    pub fn channel_direction(&self, column: ChannelColumn) -> Option<Direction> {
        self.channel_sort
            .filter(|(active, _)| *active == column)
            .map(|(_, direction)| direction)
    }

    pub fn sort_channels_by(&mut self, column: ChannelColumn) {
        let direction = match self.channel_direction(column) {
            Some(Direction::Ascending) => Direction::Descending,
            Some(Direction::Descending) => Direction::Ascending,
            None if column == ChannelColumn::Viewers => Direction::Descending,
            None => Direction::Ascending,
        };
        self.channel_sort = Some((column, direction));
        self.apply_channel_sort();
    }

    pub(super) fn update_channels(&mut self, channels: &[ChannelRow]) {
        channels.clone_into(&mut self.channels);
        self.apply_channel_sort();
    }

    fn apply_channel_sort(&mut self) {
        let Some((column, direction)) = self.channel_sort else {
            // The miner already puts the watched channel first, then eligible streams.
            return;
        };
        self.channels.sort_unstable_by(|a, b| {
            // Only reverse the selected value. Keep the watched row first and missing data last.
            let ordered = |order: Ordering| match direction {
                Direction::Ascending => order,
                Direction::Descending => order.reverse(),
            };
            b.watching
                .cmp(&a.watching)
                .then_with(|| match column {
                    ChannelColumn::Channel => ordered(compare_text(&a.name, &b.name)),
                    ChannelColumn::Game => a
                        .game
                        .is_empty()
                        .cmp(&b.game.is_empty())
                        .then_with(|| ordered(compare_text(&a.game, &b.game))),
                    ChannelColumn::Viewers => a
                        .viewers
                        .is_none()
                        .cmp(&b.viewers.is_none())
                        .then_with(|| ordered(a.viewers.cmp(&b.viewers))),
                })
                .then_with(|| compare_text(&a.name, &b.name))
                .then_with(|| a.id.cmp(&b.id))
        });
    }
}

fn compare_text(a: &str, b: &str) -> Ordering {
    a.chars()
        .flat_map(char::to_lowercase)
        .cmp(b.chars().flat_map(char::to_lowercase))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ChannelColumn::*;

    fn row(id: i64, name: &str, game: &str, viewers: Option<i64>) -> ChannelRow {
        ChannelRow {
            id,
            name: name.into(),
            game: game.into(),
            viewers,
            status: if viewers.is_some() {
                "Online"
            } else {
                "Offline"
            },
            watching: id == 1,
            eligible: id != 1 && viewers.is_some(),
            drops: viewers.is_some(),
        }
    }

    fn rows() -> [ChannelRow; 5] {
        [
            row(1, "middle", "Hitman", Some(5)),
            row(2, "alice", "Rise", Some(100)),
            row(3, "Delta", "albion", Some(9)),
            row(4, "bob", "rise", Some(0)),
            row(5, "Charlie", "", None),
        ]
    }

    fn ids(monitor: &Monitor) -> Vec<i64> {
        monitor.channels.iter().map(|row| row.id).collect()
    }

    #[test]
    fn watched_channel_stays_first_in_both_directions_of_every_sort() {
        let mut monitor = Monitor::default();
        monitor.update_channels(&rows());
        assert_eq!(ids(&monitor), [1, 2, 3, 4, 5]);
        assert_eq!(monitor.channel_direction(Channel), None);
        for (column, first, second) in [
            (Channel, [1, 2, 4, 5, 3], [1, 3, 5, 4, 2]),
            (Game, [1, 3, 2, 4, 5], [1, 2, 4, 3, 5]),
            (Viewers, [1, 2, 3, 4, 5], [1, 4, 3, 2, 5]),
        ] {
            monitor.sort_channels_by(column);
            assert_eq!(ids(&monitor), first);
            monitor.sort_channels_by(column);
            assert_eq!(ids(&monitor), second);
        }
        assert_eq!(monitor.channel_direction(Channel), None);
        assert_eq!(
            monitor.channel_direction(Viewers),
            Some(Direction::Ascending)
        );
    }

    #[test]
    fn updates_reapply_the_sort_and_pin_the_newly_watched_channel() {
        let mut monitor = Monitor::default();
        let mut channels = rows();
        monitor.update_channels(&channels);
        monitor.sort_channels_by(Viewers);
        channels[0].watching = false;
        channels[3].watching = true;
        channels[2].viewers = Some(1000);
        monitor.update_channels(&channels[..4]);
        assert_eq!(ids(&monitor), [4, 3, 2, 1]);
        assert!(monitor.channels[0].watching);
        assert_eq!(
            monitor.channel_direction(Viewers),
            Some(Direction::Descending)
        );
    }
}
