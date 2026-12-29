use super::*;
use gpui::{App, Bounds, Pixels};
use std::{
    f32::consts::TAU,
    time::{Duration, Instant},
};

const HEIGHT: f32 = 12.;
const RADIUS: f32 = 2.;
const TIP_WIDTH: f32 = 12.;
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
                    let width = f32::from(bounds.size.width);
                    if width <= 0. {
                        return;
                    }
                    let fill = gradient([rgb(HIGHLIGHT[1]), rgb(MINT)]);
                    let tip = tip_width(width, fraction);
                    let mut body = bounds;
                    // Overlap the tip with the rounded end so there is no seam.
                    body.size.width -= px((tip - RADIUS).max(0.));
                    let radius = px(RADIUS.min(width / 2.));
                    window.paint_quad(gpui::fill(body, fill).corner_radii(radius));
                    if tip == 0. {
                        return;
                    }
                    let phase = ripple_phase(minutes, window, cx);
                    wave(window, bounds, tip, rgb(0xb2f8ea), |y| crest(y, phase));
                    wave(window, bounds, tip, rgb(MINT), |y| surface(y, phase));
                },
            )
            .w(relative(fraction))
            .h_full(),
        )
}

fn tip_width(width: f32, fraction: f32) -> f32 {
    if fraction >= 1. || width <= 2. * RADIUS {
        0.
    } else {
        TIP_WIDTH.min(width / 2.)
    }
}

// Each profile runs down the bar, returning a horizontal position inside the tip.
fn crest(y: f32, phase: f32) -> f32 {
    0.78 + 0.22 * (TAU * y + phase).sin()
}

fn surface(y: f32, phase: f32) -> f32 {
    0.49 + 0.25 * (TAU * y + phase - 0.8).sin()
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
    // Ease back to the original shape so the next update starts without a jump.
    TAU * t * (2. - t)
}

fn wave(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    tip: f32,
    color: Rgba,
    profile: impl Fn(f32) -> f32,
) {
    let origin = bounds.top_right() - point(px(tip), px(0.));
    let p = |x, y| origin + point(px(tip * x), bounds.size.height * y);
    let mut path = PathBuilder::fill();
    path.move_to(p(0., 0.));
    let steps = f32::from(bounds.size.height).ceil().max(1.) as usize;
    for i in 0..=steps {
        let y = i as f32 / steps as f32;
        path.line_to(p(profile(y), y));
    }
    path.line_to(p(0., 1.));
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ripples_move_then_settle_at_their_starting_positions() {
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
    fn only_the_leading_edge_of_a_partial_fill_can_ripple() {
        assert_eq!(tip_width(0., 0.), 0.);
        assert_eq!(tip_width(2., 0.01), 0.);
        assert_eq!(tip_width(8., 0.02), 4.);
        assert_eq!(tip_width(300., 0.6), TIP_WIDTH);
        assert_eq!(tip_width(500., 1.), 0.);
    }

    #[test]
    fn the_mint_fill_and_its_highlight_stay_inside_the_tip_at_every_height() {
        for step in 0..=100 {
            let phase = TAU * step as f32 / 100.;
            for row in 0..=100 {
                let y = row as f32 / 100.;
                let fill = surface(y, phase);
                let highlight = crest(y, phase);
                assert!(0. < fill && fill < highlight && highlight <= 1.);
            }
        }
    }
}
