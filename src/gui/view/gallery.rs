use super::*;

const GAP: f32 = 11.;
const CAPTION: f32 = 40.;
const BORDER: f32 = 2.;
pub(super) const GUTTER: f32 = 16.;
pub(super) const RAIL_WIDTH: f32 = 58.;
pub(super) const PLAYER: f32 = 106.;
const FILTERS: f32 = 98.;

#[derive(Clone, Copy)]
pub(super) struct Layout {
    pub columns: usize,
    pub detail: f32,
    tile: f32,
    height: f32,
}

impl Layout {
    pub fn new(width: f32, height: f32) -> Self {
        let detail = (width * 0.31).round().clamp(292., 410.);
        let available = width - RAIL_WIDTH - detail - GUTTER * 2.;
        let columns = (((available + GAP) / (134. + GAP)).floor() as usize).max(1);
        let tile = ((available + GAP) / columns as f32).floor() - GAP;
        let room = height - PLAYER - GUTTER - FILTERS - CAPTION - 2. * BORDER - GAP;
        let height = ((tile - BORDER * 2.) * 4. / 3.).round().min(room.max(128.));
        Self {
            columns,
            detail,
            tile,
            height,
        }
    }

    fn pitch(self) -> f32 {
        self.height + CAPTION + 2. * BORDER + GAP
    }

    pub fn preload(
        self,
        scroll: &gpui::UniformListScrollHandle,
        height: f32,
        count: usize,
    ) -> std::ops::Range<usize> {
        let state = scroll.0.borrow();
        let offset = -f32::from(state.base_handle.offset().y);
        let row = state
            .deferred_scroll_to_item
            .map_or_else(
                || (offset / self.pitch()) as usize,
                |target| target.item_index,
            )
            .min(count.saturating_sub(1) / self.columns);
        let radius = (height / self.pitch()).ceil() as usize + 1;
        let start = row.saturating_sub(radius) * self.columns;
        let end = ((row + radius + 1) * self.columns).min(count);
        start..end
    }
}

pub(crate) fn neighbor(index: usize, columns: usize, len: usize, key: &str) -> usize {
    match key {
        "left" => index.saturating_sub(1),
        "right" => (index + 1).min(len - 1),
        "up" if index >= columns => index - columns,
        "down" if (index / columns + 1) * columns < len => (index + columns).min(len - 1),
        _ => index,
    }
}

impl Glosser {
    fn tile(&self, campaign: &Campaign, layout: Layout, cx: &Context<Self>) -> impl IntoElement {
        let id = campaign.id.clone();
        let selected = self.inventory.is_selected(campaign);
        let claimed = campaign.drops.iter().filter(|r| r.claimed).count();
        let total = campaign.drops.len();
        let ready = campaign.drops.iter().any(|r| !r.claimed && r.claimable);
        let live = live_reward(campaign, current(&self.miner));
        let cover = water::cover(campaign, &self.artwork, layout.height)
            .rounded(px(9.))
            .child(
                row()
                    .absolute()
                    .top(px(6.))
                    .left(px(6.))
                    .right(px(6.))
                    .gap_1()
                    .when(live.is_some(), |el| {
                        el.child(
                            row()
                                .gap_1()
                                .rounded_full()
                                .px_2()
                                .py_1()
                                .bg(rgba(0x081c25ed))
                                .child(div().size(px(6.)).rounded_full().bg(rgb(MINT)))
                                .child(mono("LIVE", 10., MINT)),
                        )
                    })
                    .when(campaign.status != "Active" && live.is_none(), |el| {
                        el.child(
                            status(campaign)
                                .bg(rgba(0x071422ed))
                                .rounded_full()
                                .px_2()
                                .py_1(),
                        )
                    })
                    .child(div().flex_1())
                    .when(!campaign.linked, |el| {
                        el.child(
                            row()
                                .flex_none()
                                .size(px(22.))
                                .rounded_full()
                                .justify_center()
                                .bg(rgba(0x071422ed))
                                .child(icon(IconName::CircleUser, 14., GOLD)),
                        )
                    }),
            )
            .child(
                column()
                    .absolute()
                    .bottom_0()
                    .w_full()
                    .h(px(50.))
                    .bg(gradient(180., 0x030c1700, 0x030c17f5))
                    .justify_end()
                    .px_2()
                    .pb_2()
                    .child(
                        row()
                            .gap_2()
                            .when(total > 0, |el| {
                                el.child(
                                    row()
                                        .flex_1()
                                        .min_w_0()
                                        .gap(px(2.))
                                        .overflow_hidden()
                                        .children(
                                            campaign
                                                .drops
                                                .iter()
                                                .map(|r| meter(shown_reward(r, live), 4.)),
                                        ),
                                )
                                .child(
                                    mono(
                                        format!("{claimed}/{total}"),
                                        10.,
                                        if ready { GOLD } else { TEXT },
                                    )
                                    .flex_none(),
                                )
                            })
                            .when(total == 0, |el| el.child(label("No drops", 11., MUTED))),
                    ),
            );
        column()
            .id(SharedString::from(format!("poster-{id}")))
            .flex_none()
            .w(px(layout.tile))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                this.focus.focus(window);
                this.inventory.selected = Some(id.clone());
                this.detail_scroll.set_offset(Default::default());
                cx.notify();
            }))
            .child(
                div()
                    .flex_none()
                    .rounded(px(11.))
                    .border(px(BORDER))
                    .border_color(rgba(if selected { 0x72e8ffff } else { 0xffffff00 }))
                    .when(!selected, |el| {
                        el.hover(|el| el.border_color(rgba(0xc2f1ffac)))
                    })
                    .child(cover),
            )
            .child(
                column()
                    .h(px(CAPTION))
                    .flex_none()
                    .justify_end()
                    .px_1()
                    .child(
                        label(
                            campaign.game.clone(),
                            14.,
                            if selected { AQUA } else { TEXT },
                        )
                        .line_height(px(18.))
                        .font_weight(FontWeight::BOLD)
                        .truncate(),
                    )
                    .child(
                        label(campaign.name.clone(), 12., MUTED)
                            .line_height(px(16.))
                            .truncate(),
                    ),
            )
            .tooltip({
                let description = format!(
                    "{} · {} · {}\n{} of {} claimed · {}",
                    campaign.game,
                    campaign.name,
                    campaign.status,
                    claimed,
                    total,
                    if campaign.linked {
                        "Account linked"
                    } else {
                        "Account not linked"
                    }
                );
                move |window, cx| Tooltip::new(description.clone()).build(window, cx)
            })
    }

    fn filters(&self, count: usize, cx: &Context<Self>) -> Div {
        column()
            .flex_none()
            .px(px(GUTTER))
            .h(px(FILTERS))
            .justify_center()
            .gap(px(10.))
            .child(
                row()
                    .gap_2()
                    .child(display("Campaigns", 24.))
                    .child(
                        mono(count.to_string(), 12., AQUA)
                            .px_2()
                            .py_1()
                            .bg(rgb(SELECTED))
                            .rounded_md(),
                    )
                    .child(div().flex_1())
                    .child(
                        div().w(relative(0.49)).max_w(px(330.)).child(
                            Input::new(&self.search)
                                .prefix(icon(IconName::Search, 15., MUTED))
                                .cleanable(true)
                                .text_size(px(13.))
                                .bg(rgba(0x07152188)),
                        ),
                    ),
            )
            .child(
                row()
                    .gap(px(4.))
                    .children(Filter::OPTIONS.map(|filter| {
                        let selected = filter == self.inventory.filter;
                        row()
                            .id(filter.label())
                            .h(px(28.))
                            .justify_center()
                            .px(px(9.))
                            .rounded_full()
                            .cursor_pointer()
                            .bg(rgba(if selected { 0x84ecffff } else { 0x091c2c91 }))
                            .when(!selected, |el| el.hover(|el| el.bg(rgb(LINE))))
                            .child(
                                label(filter.label(), 12., if selected { INK } else { MUTED })
                                    .font_weight(FontWeight::SEMIBOLD),
                            )
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.focus.focus(window);
                                this.inventory.change_filter(filter);
                                this.reveal_selection();
                                cx.notify();
                            }))
                    }))
                    .child(div().flex_1())
                    .child(
                        row()
                            .id("show-completed")
                            .gap_2()
                            .cursor_pointer()
                            .child(
                                row()
                                    .size(px(15.))
                                    .justify_center()
                                    .rounded(px(4.))
                                    .border_1()
                                    .border_color(rgb(MUTED))
                                    .when(self.inventory.show_completed, |el| {
                                        el.bg(rgb(AQUA)).border_color(rgb(AQUA)).child(icon(
                                            IconName::Check,
                                            13.,
                                            INK,
                                        ))
                                    }),
                            )
                            .child(label("Show completed", 12., TEXT))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.focus.focus(window);
                                this.inventory
                                    .set_show_completed(!this.inventory.show_completed);
                                this.reveal_selection();
                                cx.notify();
                            })),
                    ),
            )
    }

    pub(super) fn gallery(&self, visible: &[&Campaign], layout: Layout, cx: &Context<Self>) -> Div {
        column()
            .flex_1()
            .min_h_0()
            .child(self.filters(visible.len(), cx))
            .child(if visible.is_empty() {
                self.empty(true, cx)
            } else {
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .child(
                        gpui::uniform_list(
                            "campaign-list",
                            visible.len().div_ceil(layout.columns),
                            cx.processor(move |this, rows: std::ops::Range<usize>, _, cx| {
                                let start = rows.start * layout.columns;
                                let count = rows.len() * layout.columns;
                                let campaigns: Vec<_> =
                                    this.inventory.visible().skip(start).take(count).collect();
                                campaigns
                                    .chunks(layout.columns)
                                    .map(|chunk| {
                                        row()
                                            .w_full()
                                            .h(px(layout.pitch()))
                                            .px(px(GUTTER))
                                            .pb(px(GAP))
                                            .gap(px(GAP))
                                            .children(
                                                chunk.iter().map(|c| this.tile(c, layout, cx)),
                                            )
                                    })
                                    .collect()
                            }),
                        )
                        .track_scroll(self.list_scroll.clone())
                        .size_full(),
                    )
                    .vertical_scrollbar(&self.list_scroll)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn artwork_follows_scrolling_and_keyboard_jumps_after_filtering() {
        let layout = Layout::new(1040., 720.);
        let scroll = gpui::UniformListScrollHandle::new();
        let first = layout.preload(&scroll, 720., 300);
        assert!(first.contains(&0) && first.end < 300);
        scroll
            .0
            .borrow()
            .base_handle
            .set_offset(point(px(0.), px(-layout.pitch() * 20.)));
        let middle = layout.preload(&scroll, 720., 300);
        assert!(middle.contains(&80) && !middle.contains(&0));
        scroll.scroll_to_item(74, gpui::ScrollStrategy::Center);
        assert!(layout.preload(&scroll, 720., 300).contains(&299));
        assert_eq!(layout.preload(&scroll, 720., 5), 0..5);
        assert_eq!(layout.preload(&scroll, 720., 0), 0..0);
    }

    #[test]
    fn gallery_fits_each_window_and_keeps_the_last_row_reachable() {
        for width in 810..=2560 {
            let layout = Layout::new(width as f32, 510.);
            let used = RAIL_WIDTH
                + layout.detail
                + 2. * GUTTER
                + layout.columns as f32 * (layout.tile + GAP)
                - GAP;
            assert!(used <= width as f32);
            assert!(layout.columns >= 3 && layout.tile >= 134.);
            assert!(layout.pitch() <= 510. - GUTTER - PLAYER - FILTERS);
        }
        let default = Layout::new(1040., 720.);
        assert_eq!(default.columns, 4);
        assert!(default.pitch() * 2. <= 720. - FILTERS - PLAYER - GUTTER);
        let small = Layout::new(810., 510.);
        assert_eq!(small.columns, 3);
        assert!(small.height > small.tile * 1.25);
        assert!(810. - RAIL_WIDTH - small.detail - 2. * GUTTER >= 420.);
        assert_eq!(neighbor(3, 4, 6, "down"), 5);
        assert_eq!(neighbor(5, 4, 6, "up"), 1);
        assert_eq!(neighbor(5, 4, 6, "right"), 5);
        assert_eq!(neighbor(0, 4, 6, "left"), 0);
    }
}
