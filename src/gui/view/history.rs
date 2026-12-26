use super::*;
use chrono::Local;
use twitch_miner::core::twitch::Claim;

impl Glosser {
    pub(super) fn history(&self, cx: &Context<Self>) -> Div {
        let total = self.inventory.history().len();
        let count = self.inventory.history_indices().len();
        let page = column()
            .flex_1()
            .min_h_0()
            .px(px(GUTTER))
            .pt_4()
            .gap_3()
            .child(
                row()
                    .gap_3()
                    .child(
                        div()
                            .w(relative(0.35))
                            .max_w(px(360.))
                            .child(search_input(&self.history_search)),
                    )
                    .child(display("Claimed drops", 19.))
                    .when(total > 0, |el| {
                        let noun = if total == 1 { "reward" } else { "rewards" };
                        let summary = if count == total {
                            format!("{total} {noun}")
                        } else {
                            format!("{count} of {total} {noun}")
                        };
                        el.child(label(format!("{summary} · Newest first"), 12., MUTED))
                    }),
            );
        if count == 0 {
            let message = if total > 0 {
                "No matching drops. Try another game or drop name."
            } else if self.inventory.loading {
                "Loading claimed drops…"
            } else if self.inventory.error.is_some() {
                "Couldn’t load claimed drops. Refresh your inventory to try again."
            } else {
                "No claimed drops yet."
            };
            return page.child(
                column()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .child(icon(
                        if total > 0 {
                            IconName::Search
                        } else {
                            IconName::Inbox
                        },
                        23.,
                        MUTED,
                    ))
                    .child(label(message, 14., MUTED)),
            );
        }
        page.child(
            line(
                label("Game", 12., MUTED),
                label("Drop", 12., MUTED),
                label("Claimed (local time)", 12., MUTED),
            )
            .flex_none()
            .h(px(32.))
            .bg(rgb(PANEL)),
        )
        .child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .child(
                    gpui::uniform_list(
                        "history-rows",
                        count,
                        cx.processor(|this, range: std::ops::Range<usize>, _, _| {
                            let history = this.inventory.history();
                            this.inventory.history_indices()[range]
                                .iter()
                                .map(|&index| history_row(index, &history[index]))
                                .collect()
                        }),
                    )
                    .track_scroll(self.history_scroll.clone())
                    .size_full(),
                )
                .vertical_scrollbar(&self.history_scroll),
        )
    }
}

fn line(game: Div, drop: Div, when: Div) -> Div {
    row()
        .w_full()
        .gap_3()
        .px_3()
        .border_b_1()
        .border_color(rgb(LINE))
        .child(game.flex_1().min_w_0().truncate())
        .child(drop.flex_1().min_w_0().truncate())
        .child(when.w(px(184.)).flex_none())
}

fn history_row(index: usize, claim: &Claim) -> impl IntoElement {
    let time = claim
        .at
        .map(|at| {
            at.with_timezone(&Local)
                .format("%b %d, %Y  %H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|| "Time unavailable".into());
    let game = crate::inventory::history_game(claim);
    let description = format!("{game} · {}\n{time}", claim.reward);
    line(
        label(
            game.to_owned(),
            13.,
            if claim.game.is_some() { TEXT } else { MUTED },
        ),
        label(claim.reward.clone(), 13., TEXT).font_weight(FontWeight::SEMIBOLD),
        mono(time, 12., MUTED),
    )
    .id(("history", index))
    .h(px(44.))
    .hover(|el| el.bg(rgb(SESSION)))
    .tooltip(move |window, cx| Tooltip::new(description.clone()).build(window, cx))
}
