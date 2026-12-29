use super::*;
use std::time::Instant;

#[derive(Default)]
pub(crate) struct Motion {
    reward: Option<(String, String)>,
    from: f32,
    to: f32,
    started: Option<Instant>,
}

impl Motion {
    pub(super) fn frame(&mut self, live: Option<&NowMining>, window: &Window) -> f32 {
        let (fraction, moving) = self.sample(live, Instant::now(), window.is_window_active());
        if moving {
            window.request_animation_frame();
        }
        fraction
    }

    fn sample(&mut self, live: Option<&NowMining>, now: Instant, animate: bool) -> (f32, bool) {
        let key = live.map(|s| (s.campaign_id.as_str(), s.reward.id.as_str()));
        let target = live.map_or(0., |s| progress(&s.reward));
        let changed = self.reward.as_ref().map(|(c, d)| (c.as_str(), d.as_str())) != key;
        if changed || self.to != target {
            self.from = if changed { 0. } else { self.value(now) };
            self.to = target;
            self.reward = key.map(|(c, d)| (c.to_owned(), d.to_owned()));
            self.started = (self.from != target).then_some(now);
        }
        let value = if animate { self.value(now) } else { target };
        if value == target {
            self.started = None;
        }
        (value, self.started.is_some())
    }

    fn value(&self, now: Instant) -> f32 {
        let Some(start) = self.started else {
            return self.to;
        };
        let elapsed = now.duration_since(start).as_secs_f32() / 0.48;
        if elapsed == 0. {
            // Avoid rounding the previous frame through a new target on retarget.
            self.from
        } else if elapsed >= 1. {
            self.to
        } else {
            self.to + (self.from - self.to) * (1. - elapsed).powi(3)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn first_frame_keeps_the_exact_starting_value() {
        let now = Instant::now();
        let motion = Motion {
            from: 0.1,
            to: 1.,
            started: Some(now),
            ..Default::default()
        };
        assert_eq!(motion.value(now), motion.from);
    }

    #[test]
    fn progress_settles_and_retargets_from_the_drawn_position() {
        let mut motion = Motion::default();
        let mut live = NowMining {
            game: "Game".into(),
            channel: "Channel".into(),
            campaign_id: "a".into(),
            reward: Reward {
                id: "first".into(),
                name: String::new(),
                images: vec![],
                minutes: 30,
                required: 60,
                claimed: false,
                claimable: false,
                estimated: false,
                ..Default::default()
            },
        };
        let now = Instant::now();
        let mid = now + Duration::from_millis(200);
        assert_eq!(motion.sample(Some(&live), now, true), (0., true));
        let (drawn, moving) = motion.sample(Some(&live), mid, true);
        assert!(moving && drawn > 0. && drawn < 0.5);
        live.reward.claimed = true;
        assert_eq!(motion.sample(Some(&live), mid, true), (drawn, true));
        let end = now + Duration::from_secs(1);
        assert_eq!(motion.sample(Some(&live), end, true), (1., false));
        assert_eq!(motion.sample(Some(&live), end, true), (1., false));
        live.campaign_id = "b".into();
        assert_eq!(motion.sample(Some(&live), end, true), (0., true));
        live.reward.id = "second".into();
        assert_eq!(motion.sample(Some(&live), end, false), (1., false));
        assert_eq!(motion.sample(None, end, true), (0., false));
    }
}
