use super::{Campaign, Reward};
use chrono::{DateTime, Duration, Utc};
use std::collections::HashMap;

#[derive(Debug, PartialEq, Eq)]
pub enum Urgency {
    Day,
    Hours,
    Minutes,
}

fn duration_text(duration: Duration) -> String {
    let minutes = duration.num_minutes();
    match (minutes / 60, minutes % 60) {
        (0, 0) => "<1m".into(),
        (0, m) => format!("{m}m"),
        (h, 0) => format!("{h}h"),
        (h, m) => format!("{h}h {m}m"),
    }
}

impl Campaign {
    pub fn countdown(&self, now: DateTime<Utc>) -> Option<(Urgency, String)> {
        let left = self.ends_at - now;
        if self.status != "Active" || left <= Duration::zero() || left > Duration::days(1) {
            return None;
        }
        let (urgency, time) = if left < Duration::hours(1) {
            (Urgency::Minutes, duration_text(left))
        } else if left <= Duration::hours(6) {
            (Urgency::Hours, duration_text(left))
        } else {
            (Urgency::Day, format!("{}h", left.num_hours()))
        };
        Some((urgency, format!("Ends in {time}")))
    }

    pub fn time_warning(&self, now: DateTime<Utc>, live: Option<&Reward>) -> Option<String> {
        if self.status != "Active" || now >= self.ends_at {
            return None;
        }
        let mut finishes = HashMap::new();
        self.drops
            .iter()
            .filter_map(|drop| {
                let deadline = self.ends_at.min(drop.ends_at);
                let finish = self.earliest_finish(drop, now, live, &mut finishes)?;
                (finish > now && finish > deadline).then_some((deadline, finish, drop))
            })
            .min_by_key(|&(deadline, finish, _)| {
                (deadline <= now, deadline, std::cmp::Reverse(finish))
            })
            .map(|(deadline, finish, drop)| {
                if deadline <= now {
                    format!("The watch window for {} has closed.", drop.name)
                } else {
                    format!(
                        "{} needs at least {}. Only {} left.",
                        drop.name,
                        duration_text(finish - now),
                        duration_text(deadline - now)
                    )
                }
            })
    }

    fn earliest_finish<'a>(
        &'a self,
        drop: &'a Reward,
        now: DateTime<Utc>,
        live: Option<&Reward>,
        finishes: &mut HashMap<&'a str, Option<DateTime<Utc>>>,
    ) -> Option<DateTime<Utc>> {
        if let Some(finish) = finishes.get(drop.id.as_str()) {
            return *finish;
        }
        let progress = live.filter(|r| r.id == drop.id).unwrap_or(drop);
        let minutes = progress.required.saturating_sub(progress.minutes.max(0));
        if progress.claimed || progress.claimable || minutes <= 0 {
            return Some(now);
        }
        finishes.insert(&drop.id, None);
        let mut start = now.max(drop.starts_at);
        for id in &drop.prerequisites {
            let prior = self.drops.iter().find(|r| r.id == *id)?;
            start = start.max(self.earliest_finish(prior, now, live, finishes)?);
        }
        let finish = start.checked_add_signed(Duration::minutes(i64::from(minutes)));
        finishes.insert(&drop.id, finish);
        finish
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> DateTime<Utc> {
        "2026-12-31T22:00:00Z".parse().unwrap()
    }

    fn drop(id: &str, minutes: i32, requires: &[&str]) -> Reward {
        Reward {
            id: id.into(),
            name: id.into(),
            starts_at: now() - Duration::hours(1),
            ends_at: now() + Duration::days(1),
            prerequisites: requires.iter().map(|s| s.to_string()).collect(),
            required: minutes,
            ..Default::default()
        }
    }

    fn campaign(drops: Vec<Reward>) -> Campaign {
        Campaign {
            id: "campaign".into(),
            name: "Winter".into(),
            game: "Game".into(),
            status: "Active".into(),
            starts_at: now() - Duration::hours(1),
            ends_at: now() + Duration::hours(2),
            cover: None,
            link_url: String::new(),
            linked: true,
            drops,
        }
    }

    #[test]
    fn badge_thresholds_and_last_seconds() {
        let mut c = campaign(vec![]);
        for (seconds, expected) in [
            (86401, None),
            (86400, Some((Urgency::Day, "Ends in 24h"))),
            (64800, Some((Urgency::Day, "Ends in 18h"))),
            (21600, Some((Urgency::Hours, "Ends in 6h"))),
            (16320, Some((Urgency::Hours, "Ends in 4h 32m"))),
            (3600, Some((Urgency::Hours, "Ends in 1h"))),
            (2520, Some((Urgency::Minutes, "Ends in 42m"))),
            (1, Some((Urgency::Minutes, "Ends in <1m"))),
            (0, None),
        ] {
            c.ends_at = now() + Duration::seconds(seconds);
            assert_eq!(c.countdown(now()), expected.map(|(u, s)| (u, s.to_owned())));
        }
    }

    #[test]
    fn inactive_campaigns_never_warn() {
        let mut c = campaign(vec![drop("A", 180, &[])]);
        for status in ["Upcoming", "Expired"] {
            c.status = status.into();
            assert!(c.countdown(now()).is_none());
            assert!(c.time_warning(now(), None).is_none());
        }
    }

    #[test]
    fn parallel_drops_overlap_and_prerequisites_use_the_longest_path() {
        let mut c = campaign(vec![
            drop("A", 90, &[]),
            drop("B", 60, &[]),
            drop("C", 30, &["A", "B"]),
        ]);
        assert!(c.time_warning(now(), None).is_none());
        c.drops[2].required = 90;
        let warning = c.time_warning(now(), None).unwrap();
        assert!(warning.contains("3h") && warning.contains("2h") && warning.contains("C"));
        let mut live = c.drops[0].clone();
        live.minutes = 70;
        assert!(c.time_warning(now(), Some(&live)).is_some());
        c.drops[1].claimed = true;
        assert!(c.time_warning(now(), Some(&live)).is_none());
    }

    #[test]
    fn a_closed_window_does_not_hide_an_upcoming_shortfall() {
        let mut c = campaign(vec![
            drop("Expired drop", 60, &[]),
            drop("Final drop", 180, &[]),
        ]);
        c.drops[0].ends_at = now();
        assert!(c.time_warning(now(), None).unwrap().contains("Final drop"));
        c.drops[1].claimed = true;
        assert!(c.time_warning(now(), None).unwrap().contains("closed"));
    }

    #[test]
    fn incomplete_or_cyclic_prerequisites_do_not_invent_a_deadline() {
        let c = campaign(vec![
            drop("A", 150, &["B"]),
            drop("B", 150, &["A"]),
            drop("C", 150, &["missing"]),
        ]);
        assert!(c.time_warning(now(), None).is_none());
    }

    #[test]
    fn individual_windows_and_completed_rewards_override_campaign_time() {
        let mut c = campaign(vec![drop("A", 45, &[])]);
        c.drops[0].ends_at = now() + Duration::minutes(40);
        assert!(c.time_warning(now(), None).unwrap().contains("40m"));
        c.drops[0].claimable = true;
        assert!(c.time_warning(now(), None).is_none());
        c.drops[0].claimable = false;
        c.drops[0].ends_at = c.ends_at;
        c.drops[0].starts_at = now() + Duration::minutes(85);
        assert!(c.time_warning(now(), None).is_some());
        c.drops[0].minutes = 45;
        assert!(c.time_warning(now(), None).is_none());
    }
}
