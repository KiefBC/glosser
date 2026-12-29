use super::*;
use crate::model::deadlines::DropTiming;

fn timing_summary(timings: &[DropTiming]) -> Option<String> {
    let missed = timings.iter().filter(|t| t.out_of_time()).count();
    if missed == 0 {
        return None;
    }
    let reachable = timings
        .iter()
        .filter(|&&t| t == DropTiming::Reachable)
        .count();
    if reachable == 0 || timings.contains(&DropTiming::Unknown) {
        let unit = if missed == 1 { "drop" } else { "drops" };
        return Some(format!("Not enough time for {missed} {unit}"));
    }
    let remaining = reachable + missed;
    Some(format!(
        "Time for {reachable} of {remaining} remaining drops"
    ))
}

fn reward_row(
    index: usize,
    drop: &Reward,
    art: &Artwork,
    live: bool,
    timing: DropTiming,
) -> impl IntoElement {
    let color = if live {
        MINT
    } else {
        completed_reward_color(drop).unwrap_or(ACCENT)
    };
    let time = if drop.required <= 0 {
        "Watch time unavailable".into()
    } else if drop.claimed || drop.claimable {
        format!("{} min required", drop.required)
    } else {
        drop.watch_time()
    };
    let mut images = drop
        .images
        .iter()
        .filter_map(|url| art.paths.get(url))
        .peekable();
    let has_art = images.peek().is_some();
    row()
        .id((SharedString::from(drop.id.clone()), index))
        .flex_none()
        .py_3()
        .gap_3()
        .border_b_1()
        .border_color(rgb(LINE))
        .child(
            column()
                .gap_1()
                .flex_none()
                .children(images.map(|path| thumbnail(path, 44., 44.)))
                .when(!has_art, |el| {
                    el.child(
                        row()
                            .justify_center()
                            .size(px(44.))
                            .rounded(px(4.))
                            .bg(rgb(SURFACE))
                            .child(mono(format!("{:02}", index + 1), 12., MUTED)),
                    )
                }),
        )
        .child(
            column()
                .flex_1()
                .min_w_0()
                .gap(px(5.))
                .when(live, |el| el.child(label("Now mining", 12., MINT)))
                .child(
                    row()
                        .flex_wrap()
                        .gap_1p5()
                        .justify_between()
                        .child(
                            label(drop.name.clone(), 14., TEXT).font_weight(FontWeight::SEMIBOLD),
                        )
                        .when_some(timing.warning(), |el, warning| {
                            el.child(
                                row()
                                    .gap_1()
                                    .flex_none()
                                    .child(icon(IconName::TriangleAlert, 13., GOLD))
                                    .child(label(warning, 12., GOLD)),
                            )
                        }),
                )
                .when(
                    !drop.claimed && !drop.claimable && drop.required > 0,
                    |el| el.child(row().child(meter(drop))),
                )
                .child(
                    row()
                        .flex_wrap()
                        .justify_between()
                        .gap_1()
                        .child(label(time, 12., MUTED))
                        .child(
                            row()
                                .gap_1()
                                .when(drop.claimed, |el| {
                                    el.child(icon(IconName::Check, 13., MINT))
                                })
                                .child(
                                    label(reward_state(drop), 12., color)
                                        .font_weight(FontWeight::SEMIBOLD),
                                ),
                        ),
                ),
        )
}

fn account_status(campaign: &Campaign) -> impl IntoElement {
    if let Some(url) = campaign.account_link() {
        let host = url.host_str().unwrap_or("Twitch").to_owned();
        row()
            .id("link-account")
            .gap_1p5()
            .rounded(px(4.))
            .px_2()
            .py_1()
            .bg(rgb(WARNING_BG))
            .hover(|el| el.bg(rgb(0x50392a)))
            .cursor_pointer()
            .child(label("Link account", 12., GOLD).font_weight(FontWeight::SEMIBOLD))
            .child(icon(IconName::ExternalLink, 13., GOLD))
            .tooltip(move |window, cx| {
                Tooltip::new(format!("Open {host} in your browser")).build(window, cx)
            })
            .on_click(move |_, _, cx| cx.open_url(url.as_str()))
            .into_any_element()
    } else {
        row()
            .gap_1p5()
            .child(icon(IconName::Check, 13., MUTED))
            .child(label("Account linked", 12., MUTED))
            .into_any_element()
    }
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
            .border_color(rgb(LINE))
            .bg(rgb(PANEL));
        let Some(campaign) = selected else {
            return panel
                .justify_center()
                .items_center()
                .gap_3()
                .child(icon(IconName::Inbox, 22., MUTED))
                .child(label("No campaign selected", 14., MUTED));
        };
        let now = chrono::Utc::now();
        let live = live_reward(campaign, current);
        let timings = campaign.drop_timings(now, live);
        let rewards = campaign.drops.iter().map(|r| shown_reward(r, live));
        let claimed = rewards.clone().filter(|r| r.claimed).count();
        let ready = rewards
            .clone()
            .filter(|r| !r.claimed && r.claimable)
            .count();
        let total = campaign.drops.len();
        let deadline = if campaign.status == "Expired" {
            "Ended"
        } else {
            "Ends"
        };
        let header = column()
            .flex_none()
            .gap_3()
            .px(px(GUTTER))
            .py_4()
            .border_b_1()
            .border_color(rgb(LINE))
            .child(
                row()
                    .justify_between()
                    .child(label("Selected campaign", 13., MUTED).font_weight(FontWeight::SEMIBOLD))
                    .child(account_status(campaign)),
            )
            .child(
                row()
                    .gap_3()
                    .child(identity::cover(campaign, &self.artwork, 60.))
                    .child(
                        column()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(display(campaign.game.clone(), 18.))
                            .child(label(campaign.name.clone(), 13., MUTED))
                            .child(
                                row()
                                    .gap_2()
                                    .child(status(campaign, campaign.countdown(now)))
                                    .when(live.is_some(), |el| {
                                        el.child(label("Mining", 12., MINT))
                                    }),
                            ),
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
            );
        let body = column()
            .flex_none()
            .px(px(GUTTER))
            .py_4()
            .child(
                row()
                    .justify_between()
                    .child(display("Drops", 16.))
                    .when(total > 0, |el| {
                        el.child(label(format!("{claimed} of {total} claimed"), 12., MUTED))
                    }),
            )
            .when_some(timing_summary(&timings), |el, summary| {
                el.child(
                    label(summary, 13., GOLD)
                        .id("drop-time-estimate")
                        .mt_2()
                        .tooltip(|window, cx| {
                            Tooltip::new("Assumes continuous watching and claiming each drop as soon as it is ready.").build(window, cx)
                        }),
                )
            })
            .when(ready > 0, |el| {
                el.child(
                    row()
                        .id("claim-inventory")
                        .mt_2()
                        .rounded(px(5.))
                        .bg(rgb(WARNING_BG))
                        .px_3()
                        .py_2()
                        .gap_2()
                        .justify_between()
                        .flex_wrap()
                        .cursor_pointer()
                        .hover(|el| el.bg(rgb(0x50392a)))
                        .child(label(format!("{ready} ready to claim"), 13., GOLD))
                        .child(
                            row().gap_1()
                                .child(label("Open Twitch inventory", 12., GOLD).font_weight(FontWeight::SEMIBOLD))
                                .child(icon(IconName::ExternalLink, 13., GOLD)),
                        )
                        .on_click(|_, _, cx| cx.open_url(crate::model::INVENTORY_URL)),
                )
            })
            .when(total == 0, |el| {
                el.child(label("No drops are listed for this campaign.", 14., MUTED).mt_2())
            })
            .children(rewards.zip(timings).enumerate().map(|(index, (reward, timing))| {
                let watching = live.is_some_and(|r| r.id == reward.id);
                reward_row(index, reward, &self.artwork, watching, timing)
            }));
        panel
            .child(
                column()
                    .id("details")
                    .size_full()
                    .track_scroll(&self.detail_scroll)
                    .overflow_y_scroll()
                    .child(header)
                    .child(body),
            )
            .vertical_scrollbar(&self.detail_scroll)
    }
}

#[cfg(test)]
mod tests {
    use super::{timing_summary, DropTiming::*};
    use chrono::Duration;

    #[test]
    fn estimate_counts_only_remaining_watch_time() {
        let late = TooLate(Duration::minutes(30));
        assert_eq!(
            timing_summary(&[Complete, Reachable, Reachable, late, Blocked, Blocked]).as_deref(),
            Some("Time for 2 of 5 remaining drops")
        );
        assert_eq!(timing_summary(&[Complete, Reachable, Unknown]), None);
        assert_eq!(timing_summary(&[]), None);
    }

    #[test]
    fn incomplete_data_does_not_count_as_a_missed_drop() {
        assert_eq!(
            timing_summary(&[Reachable, Unknown, Closed]).as_deref(),
            Some("Not enough time for 1 drop")
        );
        assert_eq!(
            timing_summary(&[Closed, Blocked]).as_deref(),
            Some("Not enough time for 2 drops")
        );
    }
}
