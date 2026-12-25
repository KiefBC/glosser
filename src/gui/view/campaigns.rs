use super::*;

const ROW_HEIGHT: f32 = 64.;
const FILTERS: f32 = 86.;
const COVER: f32 = 33.;
const STATUS_WIDTH: f32 = 100.;
const PROGRESS_WIDTH: f32 = 92.;
const GAP: f32 = 12.;

#[derive(Clone, Copy)]
pub(super) struct Layout {
    pub detail: f32,
    pub session_height: f32,
    list_height: f32,
}

impl Layout {
    pub fn new(width: f32, height: f32) -> Self {
        let detail = (width * 0.39).round().clamp(326., 520.);
        let session_height = if height < 600. { 84. } else { 100. };
        let list_height = height - HEADER_HEIGHT - session_height - HEALTH_HEIGHT - FILTERS;
        Self {
            detail,
            session_height,
            list_height,
        }
    }

    pub fn preload(
        self,
        scroll: &gpui::UniformListScrollHandle,
        count: usize,
    ) -> std::ops::Range<usize> {
        let state = scroll.0.borrow();
        let offset = -f32::from(state.base_handle.offset().y);
        let row = state
            .deferred_scroll_to_item
            .map_or_else(
                || (offset / ROW_HEIGHT) as usize,
                |target| target.item_index,
            )
            .min(count.saturating_sub(1));
        let radius = (self.list_height / ROW_HEIGHT).ceil() as usize + 2;
        row.saturating_sub(radius)..(row + radius + 1).min(count)
    }
}

pub(crate) fn neighbor(index: usize, len: usize, key: &str) -> usize {
    match key {
        "left" | "up" => index.saturating_sub(1),
        "right" | "down" => (index + 1).min(len.saturating_sub(1)),
        _ => index,
    }
}

impl Glosser {
    fn campaign_row(&self, campaign: &Campaign, cx: &Context<Self>) -> impl IntoElement {
        let id = campaign.id.clone();
        let selected = self.inventory.is_selected(campaign);
        let live = live_reward(campaign, current(&self.miner));
        let rewards = campaign.drops.iter().map(|r| shown_reward(r, live));
        let claimed = rewards.clone().filter(|r| r.claimed).count();
        let ready = rewards
            .clone()
            .filter(|r| !r.claimed && r.claimable)
            .count();
        let total = campaign.drops.len();
        let linked = if campaign.linked {
            "Linked"
        } else {
            "Not linked"
        };
        let description = format!(
            "{} · {} · {}\n{} of {} claimed · {}",
            campaign.game, campaign.name, campaign.status, claimed, total, linked,
        );
        let summary = if total == 0 {
            "No drops".into()
        } else if ready > 0 {
            format!("{ready} ready")
        } else {
            format!("{claimed}/{total} claimed")
        };
        row()
            .id(SharedString::from(format!("campaign-{id}")))
            .relative()
            .w_full()
            .h(px(ROW_HEIGHT))
            .px(px(GUTTER))
            .gap(px(GAP))
            .border_b_1()
            .border_color(rgb(LINE))
            .cursor_pointer()
            .when(selected, |el| {
                el.bg(rgb(SELECTED)).child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .h_full()
                        .w(px(3.))
                        .bg(rgb(ACCENT)),
                )
            })
            .when(!selected, |el| el.hover(|el| el.bg(rgb(SESSION))))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.focus.focus(window);
                this.inventory.selected = Some(id.clone());
                this.detail_scroll.set_offset(Default::default());
                cx.notify();
            }))
            .child(identity::cover(campaign, &self.artwork, COVER))
            .child(
                column()
                    .flex_1()
                    .min_w_0()
                    .gap(px(3.))
                    .child(
                        row()
                            .gap_2()
                            .child(
                                label(campaign.game.clone(), 14., TEXT)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .truncate(),
                            )
                            .when(live.is_some(), |el| {
                                el.child(
                                    label("Mining", 11., MINT)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .flex_none(),
                                )
                            }),
                    )
                    .child(label(campaign.name.clone(), 12., MUTED).truncate()),
            )
            .child(
                column()
                    .w(px(STATUS_WIDTH))
                    .flex_none()
                    .gap_1()
                    .child(status(campaign, campaign.countdown(chrono::Utc::now())))
                    .child(label(
                        linked,
                        12.,
                        if campaign.linked { MUTED } else { GOLD },
                    )),
            )
            .child(
                column()
                    .w(px(PROGRESS_WIDTH))
                    .flex_none()
                    .gap_2()
                    .child(row().justify_end().child(label(
                        summary,
                        12.,
                        if ready > 0 { GOLD } else { MUTED },
                    )))
                    .when(total != 0, |el| {
                        el.child(
                            row()
                                .gap(px(2.))
                                .overflow_hidden()
                                .children(rewards.map(meter)),
                        )
                    }),
            )
            .tooltip(move |window, cx| Tooltip::new(description.clone()).build(window, cx))
    }

    fn filters(&self, count: usize, cx: &Context<Self>) -> Div {
        column()
            .flex_none()
            .px(px(GUTTER))
            .h(px(FILTERS))
            .justify_center()
            .gap_2()
            .border_b_1()
            .border_color(rgb(LINE))
            .child(
                row()
                    .gap_2()
                    .child(display("Campaigns", 19.))
                    .child(mono(count.to_string(), 12., MUTED))
                    .child(div().flex_1())
                    .child(
                        div().w(relative(0.52)).max_w(px(360.)).child(
                            Input::new(&self.search)
                                .prefix(icon(IconName::Search, 15., MUTED))
                                .cleanable(true)
                                .text_size(px(13.))
                                .bg(rgb(PANEL)),
                        ),
                    ),
            )
            .child(
                row()
                    .gap(px(3.))
                    .children(Filter::OPTIONS.map(|filter| {
                        let selected = filter == self.inventory.filter;
                        row()
                            .id(filter.label())
                            .h(px(26.))
                            .justify_center()
                            .px_2()
                            .rounded(px(4.))
                            .cursor_pointer()
                            .when(selected, |el| el.bg(rgb(SELECTED)))
                            .when(!selected, |el| el.hover(|el| el.bg(rgb(SURFACE))))
                            .child(
                                label(filter.label(), 12., if selected { ACCENT } else { MUTED })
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
                                    .size(px(14.))
                                    .justify_center()
                                    .rounded(px(3.))
                                    .border_1()
                                    .border_color(rgb(MUTED))
                                    .when(self.inventory.show_completed, |el| {
                                        el.bg(rgb(ACCENT)).border_color(rgb(ACCENT)).child(icon(
                                            IconName::Check,
                                            12.,
                                            INK,
                                        ))
                                    }),
                            )
                            .child(label("Show completed", 12., MUTED))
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

    pub(super) fn campaigns(&self, visible: &[&Campaign], cx: &Context<Self>) -> Div {
        column()
            .flex_1()
            .min_w_0()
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
                            visible.len(),
                            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                                this.inventory
                                    .visible()
                                    .skip(range.start)
                                    .take(range.len())
                                    .map(|campaign| this.campaign_row(campaign, cx))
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
        let first = layout.preload(&scroll, 300);
        assert!(first.contains(&0) && first.end < 300);
        scroll
            .0
            .borrow()
            .base_handle
            .set_offset(point(px(0.), px(-ROW_HEIGHT * 20.)));
        let middle = layout.preload(&scroll, 300);
        assert!(middle.contains(&20) && !middle.contains(&0));
        scroll.scroll_to_item(299, gpui::ScrollStrategy::Center);
        assert!(layout.preload(&scroll, 300).contains(&299));
        assert_eq!(layout.preload(&scroll, 5), 0..5);
        assert_eq!(layout.preload(&scroll, 0), 0..0);
    }

    #[test]
    fn browser_and_inspector_fit_with_the_session_pinned() {
        for width in 810..=2560 {
            let layout = Layout::new(width as f32, 510.);
            let browser = width as f32 - layout.detail;
            let title = browser - 2. * GUTTER - 3. * GAP - COVER - STATUS_WIDTH - PROGRESS_WIDTH;
            assert!(layout.detail >= 326. && title >= 180.);
            assert!(layout.list_height >= 4. * ROW_HEIGHT);
        }
        let default = Layout::new(1040., 720.);
        assert!(default.list_height >= 7. * ROW_HEIGHT);
        assert_eq!(default.detail, 406.);
    }

    #[test]
    fn both_arrow_pairs_move_between_rows_without_wrapping() {
        for key in ["up", "left"] {
            assert_eq!(neighbor(0, 6, key), 0);
            assert_eq!(neighbor(5, 6, key), 4);
        }
        for key in ["right", "down"] {
            assert_eq!(neighbor(3, 6, key), 4);
            assert_eq!(neighbor(5, 6, key), 5);
        }
    }
}
