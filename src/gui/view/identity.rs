use super::*;

pub(super) fn mark(size: f32) -> impl IntoElement {
    img(crate::assets::LOGO).size(px(size)).flex_none()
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
