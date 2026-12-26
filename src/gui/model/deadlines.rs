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

/// Watch-time estimates assume uninterrupted viewing and prompt claims.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropTiming {
    Complete,
    Reachable,
    Unknown,
    TooLate(Duration),
    Closed,
    Blocked,
}

impl DropTiming {
    pub fn out_of_time(self) -> bool {
        matches!(self, Self::TooLate(_) | Self::Closed | Self::Blocked)
    }

    pub fn warning(self) -> Option<String> {
        match self {
            Self::TooLate(shortfall) => Some(format!("{} short", shortfall_text(shortfall))),
            Self::Closed => Some("Watch window closed".into()),
            Self::Blocked => Some("Blocked by earlier drop".into()),
            _ => None,
        }
    }
}

fn shortfall_text(shortfall: Duration) -> String {
    // Round a deficit up so it agrees with the whole minutes left on the countdown.
    let whole = shortfall.num_minutes();
    if whole > 0 && shortfall > Duration::minutes(whole) {
        duration_text(Duration::minutes(whole + 1))
    } else {
        duration_text(shortfall)
    }
}

type Finish = Result<DateTime<Utc>, DropTiming>;

impl Campaign {
    pub fn countdown(&self, now: DateTime<Utc>) -> Option<(Urgency, String)> {
        self.countdown_until(now, self.ends_at)
    }

    pub fn countdown_until(
        &self,
        now: DateTime<Utc>,
        ends_at: DateTime<Utc>,
    ) -> Option<(Urgency, String)> {
        let left = self.ends_at.min(ends_at) - now;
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

    /// Return one estimate per row, independent of the order of the prerequisites.
    pub fn drop_timings(&self, now: DateTime<Utc>, live: Option<&Reward>) -> Vec<DropTiming> {
        let mut finishes = HashMap::new();
        self.drops
            .iter()
            .map(
                |drop| match self.earliest_finish(drop, now, live, &mut finishes) {
                    Ok(at) if at == now => DropTiming::Complete,
                    Ok(_) => DropTiming::Reachable,
                    Err(reason) => reason,
                },
            )
            .collect()
    }

    pub fn live_time_warning(&self, now: DateTime<Utc>, live: &Reward) -> Option<String> {
        let drop = self.drops.iter().find(|r| r.id == live.id)?;
        let reason = self
            .earliest_finish(drop, now, Some(live), &mut HashMap::new())
            .err()?;
        let name = &live.name;
        match reason {
            DropTiming::TooLate(shortfall) => Some(format!(
                "{name} would finish {} after the deadline.",
                shortfall_text(shortfall)
            )),
            DropTiming::Closed => Some(format!("The watch window for {name} has closed.")),
            DropTiming::Blocked => {
                Some(format!("A prerequisite for {name} cannot finish in time."))
            }
            _ => None,
        }
    }

    fn earliest_finish<'a>(
        &'a self,
        drop: &'a Reward,
        now: DateTime<Utc>,
        live: Option<&Reward>,
        finishes: &mut HashMap<&'a str, Finish>,
    ) -> Finish {
        if let Some(&finish) = finishes.get(drop.id.as_str()) {
            return finish;
        }
        let progress = live.filter(|r| r.id == drop.id).unwrap_or(drop);
        if progress.claimed
            || progress.claimable
            || (progress.required > 0 && progress.minutes >= progress.required)
        {
            return Ok(now);
        }
        if self.status != "Active" || now >= self.ends_at || progress.required <= 0 {
            return Err(DropTiming::Unknown);
        }
        let deadline = self.ends_at.min(drop.ends_at);
        if deadline <= now {
            return Err(DropTiming::Closed);
        }

        // A cycle or missing prerequisite means we cannot reliably predict a finish.
        finishes.insert(&drop.id, Err(DropTiming::Unknown));
        let mut start = Some(now.max(self.starts_at).max(drop.starts_at));
        for id in &drop.prerequisites {
            let prior = self
                .drops
                .iter()
                .find(|r| r.id == *id)
                .map(|r| self.earliest_finish(r, now, live, finishes));
            match prior {
                // Independent prerequisites can advance on the same stream.
                Some(Ok(at)) => start = start.map(|s| s.max(at)),
                // A known missed prerequisite still blocks a drop with incomplete data.
                None | Some(Err(DropTiming::Unknown)) => start = None,
                Some(Err(_)) => {
                    finishes.insert(&drop.id, Err(DropTiming::Blocked));
                    return Err(DropTiming::Blocked);
                }
            }
        }
        let minutes = progress.required - progress.minutes.max(0);
        let finish = start
            .ok_or(DropTiming::Unknown)?
            .checked_add_signed(Duration::minutes(i64::from(minutes)))
            .ok_or(DropTiming::Unknown)?;
        let result = if finish > deadline {
            Err(DropTiming::TooLate(finish - deadline))
        } else {
            Ok(finish)
        };
        finishes.insert(&drop.id, result);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use DropTiming::*;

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
            assert_eq!(c.drop_timings(now(), None), [Unknown]);
            assert_eq!(c.live_time_warning(now(), &c.drops[0]), None);
        }
        c.status = "Active".into();
        c.ends_at = now();
        assert_eq!(c.drop_timings(now(), None), [Unknown]);
    }

    #[test]
    fn four_hours_allow_two_of_five_and_only_warn_the_late_rows() {
        let mut c = campaign(vec![
            drop("First", 120, &[]),
            drop("Second", 120, &["First"]),
            drop("Third", 30, &["Second"]),
            drop("Fourth", 60, &["Third"]),
            drop("Fifth", 60, &["Fourth"]),
        ]);
        c.ends_at = now() + Duration::hours(4);
        let timings = c.drop_timings(now(), None);
        assert_eq!(
            timings,
            [
                Reachable,
                Reachable,
                TooLate(Duration::minutes(30)),
                Blocked,
                Blocked
            ]
        );
        assert_eq!(timings.iter().filter(|t| t.out_of_time()).count(), 3);
        assert_eq!(timings[1].warning(), None);
        assert_eq!(timings[2].warning().as_deref(), Some("30m short"));
        assert_eq!(
            timings[3].warning().as_deref(),
            Some("Blocked by earlier drop")
        );
        assert_eq!(shortfall_text(Duration::seconds(29 * 60 + 1)), "30m");
        assert_eq!(c.live_time_warning(now(), &c.drops[0]), None);
        let live_warning = c.live_time_warning(now(), &c.drops[2]).unwrap();
        assert!(live_warning.contains("Third") && live_warning.contains("30m"));
        let mut live = c.drops[0].clone();
        live.minutes = 30;
        assert_eq!(
            c.drop_timings(now(), Some(&live)),
            [
                Reachable,
                Reachable,
                Reachable,
                TooLate(Duration::hours(1)),
                Blocked
            ]
        );
    }

    #[test]
    fn parallel_drops_overlap_and_prerequisites_use_the_longest_path() {
        let mut c = campaign(vec![
            drop("A", 90, &[]),
            drop("B", 60, &[]),
            drop("C", 30, &["A", "B"]),
        ]);
        assert_eq!(c.drop_timings(now(), None), [Reachable; 3]);
        c.drops[2].required = 90;
        assert_eq!(c.drop_timings(now(), None)[2], TooLate(Duration::hours(1)));
        let mut live = c.drops[0].clone();
        live.minutes = 70;
        assert_eq!(
            c.drop_timings(now(), Some(&live))[2],
            TooLate(Duration::minutes(30))
        );
        c.drops[1].claimed = true;
        assert_eq!(
            c.drop_timings(now(), Some(&live)),
            [Reachable, Complete, Reachable]
        );
    }

    #[test]
    fn an_earlier_deadline_blocks_only_dependent_drops_even_out_of_order() {
        let mut c = campaign(vec![
            drop("Child", 10, &["Parent"]),
            drop("Parent", 45, &[]),
            drop("Independent", 90, &[]),
        ]);
        c.linked = false;
        c.drops[1].ends_at = now() + Duration::minutes(40);
        assert_eq!(
            c.countdown_until(now(), c.drops[1].ends_at),
            Some((Urgency::Minutes, "Ends in 40m".into()))
        );
        assert_eq!(
            c.countdown_until(now(), c.drops[2].ends_at),
            c.countdown(now())
        );
        assert_eq!(
            c.drop_timings(now(), None),
            [Blocked, TooLate(Duration::minutes(5)), Reachable]
        );
        c.drops[1].ends_at = now();
        assert_eq!(c.drop_timings(now(), None), [Blocked, Closed, Reachable]);
        c.drops[1].claimable = true;
        assert_eq!(
            c.drop_timings(now(), None),
            [Reachable, Complete, Reachable]
        );
    }

    #[test]
    fn incomplete_or_cyclic_prerequisites_do_not_invent_a_deadline() {
        let c = campaign(vec![
            drop("A", 150, &["B"]),
            drop("B", 150, &["A"]),
            drop("C", 150, &["missing"]),
            drop("D", 0, &[]),
            drop("E", 15, &["D"]),
        ]);
        assert_eq!(c.drop_timings(now(), None), [Unknown; 5]);
        assert_eq!(c.live_time_warning(now(), &drop("Missing", 150, &[])), None);
    }

    #[test]
    fn a_known_miss_blocks_a_drop_regardless_of_other_missing_prerequisites() {
        let c = campaign(vec![
            drop("A", 150, &[]),
            drop("B", 5, &["unknown", "A"]),
            drop("C", 5, &["A", "unknown"]),
        ]);
        assert_eq!(
            c.drop_timings(now(), None),
            [TooLate(Duration::minutes(30)), Blocked, Blocked]
        );
    }

    #[test]
    fn individual_starts_and_completed_rewards_override_campaign_time() {
        let mut c = campaign(vec![drop("A", 45, &[])]);
        c.drops[0].starts_at = now() + Duration::minutes(75);
        assert_eq!(c.drop_timings(now(), None), [Reachable]);
        c.drops[0].starts_at += Duration::seconds(1);
        assert_eq!(
            c.drop_timings(now(), None)[0].warning().as_deref(),
            Some("<1m short")
        );
        c.drops[0].minutes = 45;
        assert_eq!(c.drop_timings(now(), None), [Complete]);
    }
}
