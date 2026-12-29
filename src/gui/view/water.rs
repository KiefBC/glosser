use super::*;
use gpui::{App, Bounds, Pixels};
use std::{
    f32::consts::TAU,
    time::{Duration, Instant},
};

const HEIGHT: f32 = 12.;
const RADIUS: f32 = 2.;
const RIPPLE_DURATION: Duration = Duration::from_secs(6);

pub(super) fn bar(fraction: f32, minutes: i32) -> Div {
    div()
        .h(px(HEIGHT))
        .rounded(px(RADIUS))
        .bg(rgb(TRACK))
        .overflow_hidden()
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, cx| {
                    if bounds.size.width <= px(0.) {
                        return;
                    }
                    let fill = gradient([rgb(HIGHLIGHT[1]), rgb(MINT)]);
                    if fraction >= 1. || bounds.size.width <= px(2. * RADIUS) {
                        let radius = px(RADIUS).min(bounds.size.width / 2.);
                        window.paint_quad(gpui::fill(bounds, fill).corner_radii(radius));
                        return;
                    }
                    let phase = ripple_phase(minutes, window, cx);
                    wave(
                        window,
                        bounds,
                        gradient([rgb(HIGHLIGHT[0]), rgb(0xa5f5e7)]),
                        |x| crest(x, phase),
                    );
                    wave(window, bounds, fill, |x| surface(x, phase));
                },
            )
            // The surface can move vertically, but never past the current watch time.
            .w(relative(fraction))
            .h_full(),
        )
}

fn crest(x: f32, phase: f32) -> f32 {
    0.22 + 0.15 * (TAU * x / 84. + phase).sin()
}

fn surface(x: f32, phase: f32) -> f32 {
    0.38 + 0.18 * (TAU * x / 66. - 2. * phase).sin() + 0.05 * (TAU * x / 30. + phase).sin()
}

fn ripple_phase(minutes: i32, window: &mut Window, cx: &mut App) -> f32 {
    if !window.is_window_active() {
        return 0.;
    }
    // One short ripple per watch-time update. GPUI drops the timer with the
    // element state when the window loses focus or the bar disappears.
    let key = ("watch-ripple", minutes.max(0) as u32);
    let clock = window.use_keyed_state(key, cx, |window, cx| {
        let start = Instant::now();
        let task = window.spawn(cx, async move |cx| {
            while start.elapsed() < RIPPLE_DURATION {
                cx.background_executor()
                    .timer(Duration::from_millis(80))
                    .await;
                if cx.update(|window, _| window.refresh()).is_err() {
                    break;
                }
            }
        });
        (start, task)
    });
    phase_at(clock.read(cx).0.elapsed())
}

fn phase_at(elapsed: Duration) -> f32 {
    let t = elapsed.min(RIPPLE_DURATION).as_secs_f32() / RIPPLE_DURATION.as_secs_f32();
    // Ease back to the original surface so the next update starts without a jump.
    TAU * t * (2. - t)
}

fn wave(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    fill: Background,
    surface: impl Fn(f32) -> f32,
) {
    let width = f32::from(bounds.size.width);
    let height = f32::from(bounds.size.height);
    let p = |x, y| bounds.origin + point(px(x), px(y));
    let mut path = PathBuilder::fill();
    let r = RADIUS;
    let left = height * surface(r);
    path.move_to(p(0., height - r));
    path.line_to(p(0., left + r));
    path.curve_to(p(r, left), p(0., left));
    let steps = ((width - 2. * r) / 4.).ceil() as usize;
    for i in 1..=steps {
        let x = r + (width - 2. * r) * i as f32 / steps as f32;
        path.line_to(p(x, height * surface(x)));
    }
    let right = height * surface(width - r);
    path.curve_to(p(width, right + r), p(width, right));
    path.line_to(p(width, height - r));
    path.curve_to(p(width - r, height), p(width, height));
    path.line_to(p(r, height));
    path.curve_to(p(0., height - r), p(0., height));
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, fill);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ripples_move_then_settle_at_their_starting_levels() {
        let start = phase_at(Duration::ZERO);
        let moving = phase_at(Duration::from_millis(500));
        let settled = phase_at(RIPPLE_DURATION);
        assert_eq!(settled, phase_at(Duration::from_secs(60)));
        for level in [crest, surface] {
            assert!((level(0., start) - level(0., moving)).abs() > 0.05);
            assert!((level(0., start) - level(0., settled)).abs() < 1e-5);
        }
    }

    #[test]
    fn both_waves_leave_room_for_the_rounded_ends() {
        for step in 0..=100 {
            let phase = TAU * step as f32 / 100.;
            for x in 0..=500 {
                for level in [crest(x as f32, phase), surface(x as f32, phase)] {
                    let y = HEIGHT * level;
                    assert!(y >= 0. && y + 2. * RADIUS <= HEIGHT);
                }
            }
        }
    }
}
