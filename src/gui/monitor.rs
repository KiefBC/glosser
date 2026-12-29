mod channels;

pub use channels::{ChannelColumn, Direction};

use crate::mining::{ChannelRow, Event};
use chrono::Utc;
use std::collections::VecDeque;

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    #[default]
    Campaigns,
    Channels,
    Activity,
    History,
}

pub struct Entry {
    pub time: String,
    pub message: String,
}

#[derive(Default)]
pub struct Monitor {
    pub page: Page,
    pub channels: Vec<ChannelRow>,
    channel_sort: Option<(ChannelColumn, Direction)>,
    pub entries: VecDeque<Entry>,
    pub switch_error: Option<&'static str>,
    last_status: String,
}

impl Monitor {
    pub fn log(&mut self, message: impl Into<String>) {
        let message = message.into();
        if self
            .entries
            .front()
            .is_some_and(|entry| entry.message == message)
        {
            return;
        }
        self.entries.push_front(Entry {
            time: Utc::now().format("%H:%M:%S").to_string(),
            message,
        });
        self.entries.truncate(200);
    }

    pub fn clear(&mut self) {
        // Keep the current status so the next progress tick doesn't replay it.
        self.entries.clear();
    }

    pub fn reject_switch(&mut self) {
        let error = "Could not switch. Check channel availability and try again.";
        self.switch_error = Some(error);
        self.log(error);
    }

    pub fn record(&mut self, event: &Event) {
        match event {
            Event::Changed(update) => {
                self.update_channels(&update.channels);
                let message = if update.failed {
                    "Inventory refresh failed. Showing the previous inventory.".to_owned()
                } else if let Some(now) = &update.current {
                    format!(
                        "Watching {} on {} · {}",
                        now.game, now.channel, now.reward.name
                    )
                } else {
                    update.status.clone()
                };
                if message != self.last_status {
                    self.log(message.clone());
                    self.last_status = message;
                }
            }
            Event::Claimed(claim) => self.log(format!(
                "Claimed {} · {} ({}/{})",
                claim.reward, claim.game, claim.claimed, claim.total
            )),
            Event::Connection(online) => self.log(if *online {
                "WebSocket connected"
            } else {
                "WebSocket offline"
            }),
            Event::SwitchRejected => self.reject_switch(),
            Event::Finished(outcome) => {
                self.channels.clear();
                self.switch_error = None;
                self.last_status.clear();
                self.log(outcome.err().unwrap_or("Mining stopped."));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        mining::{NowMining, Update},
        model::Reward,
    };
    use twitch_miner::core::twitch::ClaimedReward;

    fn watching(channel: &str, reward: &str, minutes: i32) -> Event {
        Event::Changed(Update {
            current: Some(Box::new(NowMining {
                channel: channel.into(),
                game: "Albion Online".into(),
                campaign_id: "winter".into(),
                reward: Reward {
                    name: reward.into(),
                    minutes,
                    required: 60,
                    estimated: minutes % 2 == 1,
                    ..Default::default()
                },
            })),
            channels: Vec::new(),
            status: "Selecting a stream…".into(),
            inventory: None,
            failed: false,
            refreshing: false,
        })
    }

    #[test]
    fn activity_keeps_watch_changes_and_claims_without_minute_updates() {
        let mut monitor = Monitor::default();
        for minutes in 1..=12 {
            monitor.record(&watching("first", "Dragonfire Chest", minutes));
        }
        assert_eq!(monitor.entries.len(), 1);
        monitor.record(&Event::Claimed(ClaimedReward {
            game: "Albion Online".into(),
            reward: "Dragonfire Chest".into(),
            claimed: 1,
            total: 2,
        }));
        monitor.record(&watching("first", "Dragonfire Chest", 60));
        monitor.record(&watching("first", "Silver Chest", 0));
        monitor.record(&watching("second", "Silver Chest", 1));
        assert_eq!(monitor.entries.len(), 4);
        assert_eq!(
            monitor.entries[0].message,
            "Watching Albion Online on second · Silver Chest"
        );
        assert_eq!(
            monitor.entries[1].message,
            "Watching Albion Online on first · Silver Chest"
        );
        assert!(monitor.entries[2]
            .message
            .starts_with("Claimed Dragonfire Chest"));
    }

    #[test]
    fn clearing_activity_does_not_reannounce_the_current_stream_until_a_restart() {
        let mut monitor = Monitor::default();
        monitor.record(&watching("first", "Chest", 1));
        monitor.clear();
        monitor.record(&watching("first", "Chest", 2));
        assert!(monitor.entries.is_empty());
        monitor.record(&Event::Finished(Ok(())));
        monitor.record(&watching("first", "Chest", 3));
        assert_eq!(monitor.entries.len(), 2);
        assert_eq!(
            monitor.entries[0].message,
            "Watching Albion Online on first · Chest"
        );
    }

    #[test]
    fn activity_records_connections_claims_and_failures_without_duplicate_status_lines() {
        let mut monitor = Monitor::default();
        monitor.record(&Event::Connection(true));
        monitor.record(&Event::Connection(true));
        monitor.record(&Event::Claimed(ClaimedReward {
            game: "Example".into(),
            reward: "Crown".into(),
            claimed: 1,
            total: 2,
        }));
        monitor.record(&Event::Finished(Err("Mining stopped.")));
        assert_eq!(monitor.entries.len(), 3);
        assert_eq!(monitor.entries[0].message, "Mining stopped.");
        assert!(monitor.entries[1].message.contains("Crown"));
        assert!(monitor.entries[1].message.contains("1/2"));
        assert_eq!(monitor.entries[2].time.len(), 8);
    }

    #[test]
    fn history_evicts_oldest_records_and_can_be_cleared() {
        let mut monitor = Monitor::default();
        for i in 0..205 {
            monitor.log(format!("Progress {i}"));
        }
        assert_eq!(monitor.entries.len(), 200);
        assert_eq!(monitor.entries.back().unwrap().message, "Progress 5");
        monitor.clear();
        assert!(monitor.entries.is_empty());
    }
}
