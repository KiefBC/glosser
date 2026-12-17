use super::*;
use gpui::{fill, linear_color_stop, linear_gradient, size, Background, Bounds};

pub(super) fn gradient(angle: f32, from: u32, to: u32) -> Background {
    linear_gradient(
        angle,
        linear_color_stop(rgba(from), 0.),
        linear_color_stop(rgba(to), 1.),
    )
}

pub(super) fn glass(panel: Div) -> Div {
    panel
        .bg(gradient(150., 0x18374bbd, (RAIL << 8) | 0xe8))
        .border_1()
        .border_color(rgba(0xb1eeff32))
        .rounded(px(16.))
}

pub(super) fn swell() -> impl IntoElement {
    canvas(
        |_, _, _| (),
        |bounds, _, window, _| {
            let w = f32::from(bounds.size.width);
            let h = f32::from(bounds.size.height);
            for (depth, amplitude, phase, shade) in [
                (0.36, 0.22, 0., 0x34d8de10),
                (0.39, 0.26, 0.23, 0x58dfed0b),
                (0.42, 0.29, 0.46, 0x08142e57),
                (0.70, 0.18, 3.1, 0x080f237d),
                (0.76, 0.18, 3.55, 0x4892e51c),
                (0.80, 0.17, 4., 0x090e2099),
            ] {
                let mut wave = PathBuilder::fill();
                wave.move_to(bounds.bottom_left());
                for i in 0..=90 {
                    let u = i as f32 / 90.;
                    let y = depth + amplitude * (u * 5. + phase).cos() + 0.035 * (u * 12.).sin();
                    wave.line_to(bounds.origin + point(px(w * u), px(h * y)));
                }
                wave.line_to(bounds.bottom_right());
                wave.close();
                if let Ok(wave) = wave.build() {
                    window.paint_path(wave, rgba(shade));
                }
            }
        },
    )
    .absolute()
    .inset_0()
    .size_full()
}

pub(super) fn mark(size: f32) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            for (i, color) in [HOVER, AQUA, 0x64a7ff].into_iter().enumerate() {
                let mut wave = PathBuilder::stroke(px(size * 0.095));
                for j in 0..=32 {
                    let t = j as f32 / 32.;
                    let x = 0.08 + t * 0.84;
                    let y = 0.27 + i as f32 * 0.22 + 0.08 * (t * std::f32::consts::TAU).sin();
                    let p = bounds.origin + point(px(x * size), px(y * size));
                    if j == 0 {
                        wave.move_to(p);
                    } else {
                        wave.line_to(p);
                    }
                }
                if let Ok(path) = wave.build() {
                    window.paint_path(path, rgb(color));
                }
            }
        },
    )
    .size(px(size))
    .flex_none()
}

pub(super) fn landscape(game: &str) -> impl IntoElement {
    let seed = game
        .bytes()
        .fold(17u32, |n, b| n.wrapping_mul(31).wrapping_add(u32::from(b)));
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let (sky, horizon, moon) = [
                (0x162354ff, 0x649adaff, 0xe5edff),
                (0x0b3451ff, 0x5ce9daff, 0xcdfff3),
                (0x222654ff, 0xab8eefff, 0xf5e2ff),
                (0x273055ff, 0xfead94ff, 0xffeac6),
                (0x081e43ff, 0x42b5dfff, 0xadebff),
            ][seed as usize % 5];
            let w = f32::from(bounds.size.width);
            let h = f32::from(bounds.size.height);
            let p = |x: f32, y: f32| bounds.origin + point(px(w * x), px(h * y));
            let sun = 0.28 + (seed % 45) as f32 / 100.;
            let d = w.min(h) * 0.27;
            window.paint_quad(fill(bounds, gradient(180., sky, horizon)));
            window.paint_quad(
                fill(
                    Bounds::new(
                        p(sun, 0.43) - point(px(d / 2.), px(d / 2.)),
                        size(px(d), px(d)),
                    ),
                    rgb(moon),
                )
                .corner_radii(px(d / 2.)),
            );
            for i in 0..32 {
                let x = ((i * 241) % 359) as f32 / 359.;
                let y = ((i * i * 83 + 47) % 389) as f32 / 920.;
                window.paint_quad(fill(
                    Bounds::new(p(x, y), size(px(1.), px(1.))),
                    rgba(0xd0e7ff85),
                ));
            }
            for (i, shade) in [0x18275794, 0x0d2547ca, 0x0b1c38ff].into_iter().enumerate() {
                let mut ridge = PathBuilder::fill();
                ridge.move_to(p(0., 0.71));
                for j in 0..=72 {
                    let u = j as f32 / 72.;
                    let t = u + i as f32 * 1.4 + (seed % 37) as f32;
                    let y = 0.58 + i as f32 * 0.055 - 0.32 * (u - sun).abs()
                        + 0.04 * (t * 20.).sin()
                        + 0.015 * (t * 67.).cos();
                    ridge.line_to(p(u, y));
                }
                ridge.line_to(p(1., 0.71));
                ridge.close();
                if let Ok(path) = ridge.build() {
                    window.paint_path(path, rgba(shade));
                }
            }
            window.paint_quad(fill(
                Bounds::new(p(0., 0.70), size(px(w), px(h * 0.3))),
                gradient(180., horizon, sky),
            ));
            for i in 0..17 {
                let len = d * (0.16 + (i * 47 % 19) as f32 / 30.);
                let x = sun + (i as f32 * 2.1).sin() * 0.04;
                window.paint_quad(fill(
                    Bounds::new(
                        p(x, 0.71 + i as f32 * 0.015) - point(px(len / 2.), px(0.)),
                        size(px(len), px(1.)),
                    ),
                    rgba(0xd5faff80),
                ));
            }
        },
    )
    .size_full()
}

pub(super) fn cover(campaign: &Campaign, art: &Artwork, height: f32) -> Div {
    let path = campaign.cover.as_ref().and_then(|url| art.paths.get(url));
    let frame = div()
        .relative()
        .w_full()
        .h(px(height))
        .flex_none()
        .bg(rgb(SURFACE))
        .overflow_hidden();
    if let Some(path) = path {
        let game = campaign.game.clone();
        frame.child(
            img(path.as_path())
                .size_full()
                .object_fit(ObjectFit::Cover)
                .with_fallback(move || landscape(&game).into_any_element()),
        )
    } else {
        frame.child(landscape(&campaign.game))
    }
}
