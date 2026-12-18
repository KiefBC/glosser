use super::*;
use gpui::{Pixels, Point};
use std::{f32::consts::TAU, time::Instant};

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
        if elapsed >= 1. {
            self.to
        } else {
            self.to + (self.from - self.to) * (1. - elapsed).powi(3)
        }
    }
}

type Position = Point<Pixels>;

fn paint(window: &mut Window, path: PathBuilder, color: u32) {
    if let Ok(path) = path.build() {
        window.paint_path(path, rgb(color));
    }
}

fn offset(x: f32, y: f32) -> Position {
    point(px(x), px(y))
}

fn polar(r: f32, turns: f32) -> Position {
    let (x, y) = (turns * TAU).sin_cos();
    offset(x * r, -y * r)
}

fn circle(window: &mut Window, center: Position, r: f32, color: u32) {
    let mut disk = PathBuilder::fill();
    let radii = offset(r, r);
    disk.move_to(center - offset(r, 0.));
    disk.arc_to(radii, px(0.), false, true, center + offset(r, 0.));
    disk.arc_to(radii, px(0.), false, true, center - offset(r, 0.));
    disk.close();
    paint(window, disk, color);
}

fn arc(window: &mut Window, center: Position, r: f32, width: f32, end: f32, color: u32) {
    let mut path = PathBuilder::stroke(px(width));
    path.move_to(center + polar(r, 0.));
    let radii = offset(r, r);
    if end > 0.5 {
        path.arc_to(radii, px(0.), false, true, center + polar(r, 0.5));
    }
    path.arc_to(radii, px(0.), false, true, center + polar(r, end));
    paint(window, path, color);
}

pub(super) fn gauge(size: f32, fraction: f32, color: u32, center: impl IntoElement) -> Div {
    row()
        .relative()
        .size(px(size))
        .flex_none()
        .justify_center()
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    let c = bounds.center();

                    let r = size * 0.40;
                    let width = size * 0.055;
                    {
                        let mut ticks = PathBuilder::stroke(px(1.3));
                        for i in 0..60 {
                            let t = i as f32 / 60.;
                            ticks.move_to(c + polar(size * 0.46, t));
                            ticks
                                .line_to(c + polar(size * if i % 5 == 0 { 0.5 } else { 0.475 }, t));
                        }
                        paint(window, ticks, 0x5c99ab);
                    }
                    circle(window, c, r - width, 0x0b2434);
                    arc(window, c, r, width, 1., 0x305364);
                    let endpoint = c + polar(r, fraction);
                    if fraction > 0. {
                        arc(window, c, r, width, fraction, color);
                        circle(window, c + polar(r, 0.), width * 0.5, color);
                    }
                    circle(window, endpoint, width * 0.73, color);
                    circle(window, endpoint, width * 0.36, TEXT);
                },
            )
            .absolute()
            .inset_0()
            .size_full(),
        )
        .child(center)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn progress_settles_and_retargets_from_the_drawn_position() {
        let mut orbit = Motion::default();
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
        assert_eq!(orbit.sample(Some(&live), now, true), (0., true));
        let (drawn, moving) = orbit.sample(Some(&live), mid, true);
        assert!(moving && drawn > 0. && drawn < 0.5);
        live.reward.claimed = true;
        assert_eq!(orbit.sample(Some(&live), mid, true), (drawn, true));
        let end = now + Duration::from_secs(1);
        assert_eq!(orbit.sample(Some(&live), end, true), (1., false));
        assert_eq!(orbit.sample(Some(&live), end, true), (1., false));
        live.campaign_id = "b".into();
        assert_eq!(orbit.sample(Some(&live), end, true), (0., true));
        live.reward.id = "second".into();
        assert_eq!(orbit.sample(Some(&live), end, false), (1., false));
        assert_eq!(orbit.sample(None, end, true), (0., false));
    }
}
