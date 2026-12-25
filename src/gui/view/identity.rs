use super::*;

// The three faces of the macOS app and menu bar icon.
pub(super) fn mark(size: f32) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let p = |x: f32, y: f32| bounds.origin + point(px(x * size), px(y * size));
            for (color, points) in [
                (
                    0xe7deff,
                    [p(0.50, 0.00), p(0.94, 0.24), p(0.50, 0.48), p(0.06, 0.24)],
                ),
                (
                    0xb29aef,
                    [p(0.06, 0.30), p(0.47, 0.53), p(0.47, 1.00), p(0.06, 0.77)],
                ),
                (
                    0x865ae2,
                    [p(0.53, 0.53), p(0.94, 0.30), p(0.94, 0.77), p(0.53, 1.00)],
                ),
            ] {
                let mut face = PathBuilder::fill();
                face.add_polygon(&points, true);
                if let Ok(face) = face.build() {
                    window.paint_path(face, rgb(color));
                }
            }
        },
    )
    .size(px(size))
    .flex_none()
}

fn initials(game: &str) -> String {
    let mut words = game.split_whitespace();
    let Some(first) = words.next() else {
        return "—".into();
    };
    let mut chars = first.chars();
    let first = chars.next().unwrap();
    let second = words
        .next()
        .and_then(|w| w.chars().next())
        .or_else(|| chars.next());
    std::iter::once(first)
        .chain(second)
        .flat_map(char::to_uppercase)
        .take(2)
        .collect()
}

pub(super) fn cover(campaign: &Campaign, art: &Artwork, width: f32) -> Div {
    let path = campaign.cover.as_ref().and_then(|url| art.paths.get(url));
    let letters = initials(&campaign.game);
    let fallback = move || {
        row()
            .size_full()
            .justify_center()
            .child(mono(letters.clone(), (width * 0.32).round(), MUTED))
            .into_any_element()
    };
    let frame = div()
        .w(px(width))
        .h(px((width * 4. / 3.).round()))
        .flex_none()
        .rounded(px(4.))
        .bg(rgb(SURFACE))
        .overflow_hidden();
    if let Some(path) = path {
        frame.child(
            img(path.as_path())
                .size_full()
                .object_fit(ObjectFit::Cover)
                .with_fallback(fallback),
        )
    } else {
        frame.child(fallback())
    }
}
