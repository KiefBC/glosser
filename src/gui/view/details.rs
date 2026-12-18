use super::*;

fn reward_row(
    index: usize,
    total: usize,
    drop: &Reward,
    art: &Artwork,
    live: bool,
) -> impl IntoElement {
    let color = if live { MINT } else { reward_color(drop) };
    let state = reward_state(drop);
    let time = if drop.required <= 0 {
        "Watch time unavailable".into()
    } else if drop.claimed || drop.claimable {
        format!("{} min required", drop.required)
    } else {
        drop.watch_time()
    };
    row()
        .id((SharedString::from(drop.id.clone()), index))
        .flex_none()
        .relative()
        .py(px(13.))
        .pl(px(23.))
        .gap(px(10.))
        .when(index > 0, |el| {
            el.child(
                div()
                    .absolute()
                    .top_0()
                    .left(px(6.))
                    .w(px(2.))
                    .h(relative(0.5))
                    .bg(rgb(if drop.claimed || live { MINT } else { LINE })),
            )
        })
        .when(index + 1 < total, |el| {
            el.child(
                div()
                    .absolute()
                    .bottom_0()
                    .left(px(6.))
                    .w(px(2.))
                    .h(relative(0.5))
                    .bg(rgb(if drop.claimed { MINT } else { LINE })),
            )
        })
        .child(
            row()
                .absolute()
                .left_0()
                .top(relative(0.5))
                .mt(px(-7.))
                .size(px(14.))
                .justify_center()
                .rounded_full()
                .bg(rgb(RAIL))
                .border(px(2.))
                .border_color(rgb(if progress(drop) > 0. || live {
                    color
                } else {
                    LINE
                }))
                .when(drop.claimed, |el| {
                    el.bg(rgb(MINT)).child(icon(IconName::Check, 10., INK))
                })
                .when(!drop.claimed && (progress(drop) > 0. || live), |el| {
                    el.child(div().size(px(6.)).rounded_full().bg(rgb(color)))
                }),
        )
        .child(
            column()
                .gap_1()
                .flex_none()
                .items_center()
                .children(
                    drop.images
                        .iter()
                        .filter_map(|url| art.paths.get(url))
                        .map(|path| thumbnail(path, 56., 56.)),
                )
                .when(
                    !drop.images.iter().any(|url| art.paths.contains_key(url)),
                    |el| {
                        el.child(
                            row()
                                .justify_center()
                                .flex_none()
                                .size(px(56.))
                                .rounded_md()
                                .bg(rgb(SURFACE))
                                .border_1()
                                .border_color(rgb(LINE))
                                .when(drop.claimed, |el| {
                                    el.child(icon(IconName::Check, 16., MINT))
                                })
                                .when(drop.claimable && !drop.claimed, |el| {
                                    el.child(icon(IconName::Star, 16., GOLD))
                                })
                                .when(!drop.claimed && !drop.claimable, |el| {
                                    el.child(label(format!("{:02}", index + 1), 12., MUTED))
                                }),
                        )
                    },
                ),
        )
        .child(
            column()
                .flex_1()
                .min_w_0()
                .gap(px(6.))
                .when(live, |el| el.child(mono("NOW MINING", 10., MINT)))
                .child(
                    label(drop.name.clone(), 14., TEXT)
                        .font_weight(FontWeight::SEMIBOLD)
                        .line_height(px(18.)),
                )
                .child(row().child(meter(drop, 5.)))
                .child(
                    row()
                        .flex_wrap()
                        .justify_between()
                        .gap_1()
                        .child(label(time, 12., MUTED))
                        .child(label(state, 12., color).font_weight(FontWeight::BOLD)),
                ),
        )
}

impl Glosser {
    pub(super) fn details(
        &self,
        selected: Option<&Campaign>,
        current: Option<&NowMining>,
        width: f32,
    ) -> Div {
        let panel = column()
            .relative()
            .flex_none()
            .w(px(width))
            .h_full()
            .border_l_1()
            .border_color(rgba(0xb8edff29))
            .bg(gradient(165., 0x122c40d9, 0x081420f2));
        let Some(campaign) = selected else {
            return panel
                .justify_center()
                .items_center()
                .gap_3()
                .child(icon(IconName::Inbox, 24., MUTED))
                .child(label("No campaign selected", 14., MUTED));
        };
        let now = chrono::Utc::now();
        let live = live_reward(campaign, current);
        let claimed = campaign.drops.iter().filter(|r| r.claimed).count();
        let ready = campaign
            .drops
            .iter()
            .filter(|r| !r.claimed && r.claimable)
            .count();
        let total = campaign.drops.len();
        let account = if let Some(url) = campaign.account_link() {
            let host = url.host_str().unwrap_or("Twitch").to_owned();
            row()
                .id("link-account")
                .gap_2()
                .rounded_md()
                .px_3()
                .py_2()
                .bg(rgb(0x392d24))
                .hover(|el| el.bg(rgb(0x50392a)))
                .cursor_pointer()
                .child(icon(IconName::CircleUser, 15., GOLD))
                .child(label("Link account", 13., GOLD).font_weight(FontWeight::SEMIBOLD))
                .child(icon(IconName::ExternalLink, 13., GOLD))
                .tooltip(move |window, cx| {
                    Tooltip::new(format!("Open {host} in your browser")).build(window, cx)
                })
                .on_click(move |_, _, cx| cx.open_url(url.as_str()))
                .into_any_element()
        } else {
            row()
                .gap_2()
                .child(icon(IconName::CircleUser, 15., MINT))
                .child(label("Account linked", 13., MINT))
                .into_any_element()
        };
        let deadline = if campaign.status == "Expired" {
            "Ended"
        } else {
            "Ends"
        };
        let header = column()
            .flex_none()
            .gap(px(10.))
            .px(px(16.))
            .pt(px(18.))
            .pb(px(14.))
            .bg(gradient(145., 0x335f7659, 0x0c1f3200))
            .child(
                row()
                    .justify_between()
                    .child(mono("SELECTED CAMPAIGN", 11., AQUA))
                    .child(status(campaign, campaign.countdown(now))),
            )
            .child(
                row()
                    .gap_3()
                    .child(
                        div()
                            .w(px(66.))
                            .flex_none()
                            .child(water::cover(campaign, &self.artwork, 88.).rounded(px(8.))),
                    )
                    .child(
                        column()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(display(campaign.game.clone(), 19.))
                            .child(label(campaign.name.clone(), 13., MUTED)),
                    ),
            )
            .child(
                row()
                    .gap_2()
                    .child(icon(IconName::Calendar, 14., MUTED))
                    .child(label(
                        format!(
                            "{deadline} {}",
                            campaign.ends_at.format("%b %-d, %H:%M UTC")
                        ),
                        12.,
                        MUTED,
                    )),
            )
            .child(row().child(account));
        let body = column()
            .flex_none()
            .px(px(16.))
            .pb_5()
            .child(
                row()
                    .justify_between()
                    .mt_1()
                    .pb_2()
                    .border_b_1()
                    .border_color(rgb(LINE))
                    .child(display("Drops", 19.))
                    .when(total > 0, |el| {
                        el.child(mono(format!("{claimed}/{total} claimed"), 12., AQUA))
                    }),
            )
            .when_some(campaign.time_warning(now, live), |el, warning| {
                el.child(
                    column()
                        .mt_2()
                        .gap_1()
                        .rounded_md()
                        .bg(rgb(0x39242f))
                        .p_3()
                        .child(
                            row()
                                .gap_2()
                                .child(icon(IconName::TriangleAlert, 15., PINK))
                                .child(
                                    label("Insufficient time", 13., PINK)
                                        .font_weight(FontWeight::BOLD),
                                ),
                        )
                        .child(label(warning, 12., TEXT)),
                )
            })
            .when(ready > 0, |el| {
                el.child(
                    row()
                        .mt_2()
                        .gap_2()
                        .rounded_md()
                        .bg(rgb(0x3b2c26))
                        .p_3()
                        .child(icon(IconName::Star, 16., GOLD))
                        .child(label(
                            format!("{ready} ready to claim in your Twitch inventory"),
                            13.,
                            GOLD,
                        )),
                )
            })
            .when(total == 0, |el| {
                el.child(label("No drops are listed for this campaign.", 14., MUTED).mt_1())
            })
            .children(campaign.drops.iter().enumerate().map(|(index, reward)| {
                let watching = live.is_some_and(|r| r.id == reward.id);
                reward_row(
                    index,
                    total,
                    shown_reward(reward, live),
                    &self.artwork,
                    watching,
                )
            }));
        panel
            .child(
                column()
                    .id("details")
                    .size_full()
                    .track_scroll(&self.detail_scroll)
                    .overflow_y_scroll()
                    .child(header.with_animation(
                        SharedString::from(format!("campaign-{}", campaign.id)),
                        Animation::new(std::time::Duration::from_millis(180)),
                        |el, t| el.opacity(0.65 + 0.35 * t),
                    ))
                    .child(body),
            )
            .vertical_scrollbar(&self.detail_scroll)
    }
}
