use super::*;
use crate::{mining::ChannelRow, monitor::Page};

impl Glosser {
    pub(super) fn navigation(&self, cx: &Context<Self>) -> Div {
        row()
            .flex_none()
            .px_5()
            .gap_5()
            .bg(rgb(RAIL))
            .border_b_1()
            .border_color(rgb(LINE))
            .children(
                [
                    (Page::Campaigns, "Campaigns"),
                    (Page::Channels, "Channels"),
                    (Page::Activity, "Activity"),
                ]
                .map(|(page, title)| {
                    let selected = self.monitor.page == page;
                    row()
                        .id(title)
                        .gap_2()
                        .h(px(38.))
                        .cursor_pointer()
                        .border_b_2()
                        .border_color(if selected {
                            gpui::Hsla::from(rgb(IRIS))
                        } else {
                            gpui::transparent_black()
                        })
                        .child(
                            label(title, 13., if selected { IRIS } else { MUTED })
                                .font_weight(FontWeight::SEMIBOLD),
                        )
                        .when(
                            page == Page::Channels && !self.monitor.channels.is_empty(),
                            |el| {
                                el.child(
                                    label(self.monitor.channels.len().to_string(), 11., TEXT)
                                        .px_1p5()
                                        .bg(rgb(LINE))
                                        .rounded_md(),
                                )
                            },
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.focus.focus(window);
                            this.monitor.page = page;
                            if page == Page::Channels && !this.monitor.channels.is_empty() {
                                this.channel_scroll
                                    .scroll_to_item(0, gpui::ScrollStrategy::Top);
                            }
                            this.monitor_scroll.set_offset(Default::default());
                            cx.notify();
                        }))
                }),
            )
    }

    fn monitor_list(&self, id: &'static str, items: impl IntoIterator<Item = Div>) -> Div {
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(
                column()
                    .id(id)
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.monitor_scroll)
                    .children(items),
            )
            .vertical_scrollbar(&self.monitor_scroll)
    }

    pub(super) fn channel_list(&self, cx: &Context<Self>) -> Div {
        let active = matches!(self.miner, Miner::Active { .. });
        let channels = &self.monitor.channels;
        let hint = if !active {
            "Start mining to see the streams the miner discovers."
        } else if channels.is_empty() {
            "Waiting for Twitch to report channels for your eligible games."
        } else {
            "Switching changes the current stream. Automatic selection still follows your saved priorities."
        };
        column()
            .flex_1()
            .min_h_0()
            .px_6()
            .pt_4()
            .gap_3()
            .child(label("Mining channels", 18., TEXT).font_weight(FontWeight::SEMIBOLD))
            .child(label(hint, 13., MUTED))
            .when_some(self.monitor.switch_error, |el, message| {
                el.child(label(message, 13., GOLD))
            })
            .when(!channels.is_empty(), |el| {
                el.child(
                    channel_line("Channel", "Game", "Status", "Drops", "Viewers", MUTED)
                        .child(label("Selection", 12., MUTED).w(px(92.))),
                )
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .overflow_hidden()
                        .child(
                            gpui::uniform_list(
                                "channel-rows",
                                channels.len(),
                                cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                                    this.monitor.channels[range]
                                        .iter()
                                        .map(|channel| this.channel_row(channel, active, cx))
                                        .collect()
                                }),
                            )
                            .track_scroll(self.channel_scroll.clone())
                            .size_full(),
                        )
                        .vertical_scrollbar(&self.channel_scroll),
                )
            })
    }

    fn channel_row(&self, channel: &ChannelRow, active: bool, cx: &Context<Self>) -> Div {
        let id = channel.id;
        let eligible = active && channel.eligible;
        let viewers = channel
            .viewers
            .map(|n| n.to_string())
            .unwrap_or_else(|| "—".into());
        let drops = if channel.viewers.is_none() {
            "—"
        } else if channel.drops {
            "Enabled"
        } else {
            "Off"
        };
        let color = if channel.watching {
            MINT
        } else if eligible {
            TEXT
        } else {
            MUTED
        };
        channel_line(
            &channel.name,
            &channel.game,
            channel.status,
            drops,
            &viewers,
            color,
        )
        .h(px(46.))
        .flex_none()
        .when(channel.watching, |el| el.bg(rgb(0x211e30)))
        .child(if eligible {
            label("Switch", 13., IRIS)
                .id(SharedString::from(format!("switch-{id}")))
                .w(px(92.))
                .text_center()
                .py_1()
                .rounded_md()
                .bg(rgb(SURFACE))
                .cursor_pointer()
                .hover(|el| el.bg(rgb(LINE)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Miner::Active { session, .. } = &this.miner {
                        if session.switch(id) {
                            this.monitor.switch_error = None;
                            if let Some(row) = this.monitor.channels.iter().find(|row| row.id == id)
                            {
                                this.monitor
                                    .log(format!("Requested a switch to {}.", row.name));
                            }
                        } else {
                            this.monitor.reject_switch();
                        }
                        cx.notify();
                    }
                }))
                .into_any_element()
        } else {
            label(
                if channel.watching {
                    "Watching"
                } else {
                    "Unavailable"
                },
                12.,
                color,
            )
            .w(px(92.))
            .into_any_element()
        })
    }

    pub(super) fn activity(&self, cx: &Context<Self>) -> Div {
        let connection = match &self.miner {
            Miner::Active {
                connected: true, ..
            } => "Connected",
            Miner::Active { .. } => "Offline",
            _ => "Inactive",
        };
        let updated = self
            .inventory
            .snapshot
            .as_ref()
            .map_or("—", |s| s.updated_at.as_str());
        let channels = &self.monitor.channels;
        let online = channels.iter().filter(|r| r.viewers.is_some()).count();
        column()
            .flex_1()
            .min_h_0()
            .px_6()
            .pt_4()
            .gap_3()
            .child(
                row().gap_3().children(
                    [
                        ("WebSocket", connection.to_owned()),
                        ("Online channels", format!("{online} of {}", channels.len())),
                        ("Last inventory update", updated.to_owned()),
                    ]
                    .map(|(name, value)| {
                        column()
                            .flex_1()
                            .px_4()
                            .py_2()
                            .gap_1()
                            .rounded_md()
                            .bg(rgb(RAIL))
                            .child(label(name, 12., MUTED))
                            .child(label(value, 15., TEXT).font_weight(FontWeight::SEMIBOLD))
                    }),
                ),
            )
            .child(
                row()
                    .gap_3()
                    .child(label("Activity", 18., TEXT).font_weight(FontWeight::SEMIBOLD))
                    .child(label("Newest first · UTC · Last 200 events", 12., MUTED))
                    .child(div().flex_1())
                    .when(!self.monitor.entries.is_empty(), |el| {
                        el.child(
                            label("Clear log", 13., IRIS)
                                .id("clear-activity")
                                .cursor_pointer()
                                .hover(|el| el.underline())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.monitor.clear();
                                    this.monitor_scroll.set_offset(Default::default());
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .when(self.monitor.entries.is_empty(), |el| {
                el.child(label("No activity yet.", 13., MUTED))
            })
            .child(self.monitor_list(
                "activity-rows",
                self.monitor.entries.iter().map(|entry| {
                    row()
                        .flex_none()
                        .border_b_1()
                        .border_color(rgb(LINE))
                        .py_2()
                        .gap_3()
                        .child(label(entry.time.clone(), 12., MUTED).w(px(66.)))
                        .child(label(entry.message.clone(), 13., TEXT).flex_1().min_w_0())
                }),
            ))
    }
}

fn channel_line(
    name: &str,
    game: &str,
    status: &str,
    drops: &str,
    viewers: &str,
    color: u32,
) -> Div {
    row()
        .w_full()
        .gap_3()
        .px_3()
        .pb_1()
        .border_b_1()
        .border_color(rgb(LINE))
        .child(
            label(name.to_owned(), 13., color)
                .flex_1()
                .min_w_0()
                .truncate(),
        )
        .child(
            label(game.to_owned(), 13., color)
                .flex_1()
                .min_w_0()
                .truncate(),
        )
        .child(label(status.to_owned(), 12., color).w(px(72.)))
        .child(label(drops.to_owned(), 12., color).w(px(62.)))
        .child(label(viewers.to_owned(), 12., color).w(px(72.)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_rows_use_the_full_width_provided_by_the_virtual_list() {
        let mut line = channel_line(
            "Emiru",
            "Path of Exile 2",
            "Online",
            "Enabled",
            "13232",
            TEXT,
        );
        assert_eq!(line.style().size.width, Some(gpui::relative(1.).into()));
    }
}
