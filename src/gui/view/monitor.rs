use super::*;
use crate::{
    mining::ChannelRow,
    monitor::{ChannelColumn, Direction},
};

impl Glosser {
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

    fn sort_header(&self, column: ChannelColumn, cx: &Context<Self>) -> impl IntoElement {
        let title = match column {
            ChannelColumn::Channel => "Channel",
            ChannelColumn::Game => "Game",
            ChannelColumn::Viewers => "Viewers",
        };
        let (symbol, color) = match self.monitor.channel_direction(column) {
            Some(Direction::Ascending) => (IconName::ArrowUp, ACCENT),
            Some(Direction::Descending) => (IconName::ArrowDown, ACCENT),
            None => (IconName::ChevronsUpDown, MUTED),
        };
        row()
            .id(title)
            .w_full()
            .h(px(30.))
            .gap_1()
            .cursor_pointer()
            .hover(|el| el.underline())
            .child(label(title, 13., color))
            .child(icon(symbol, 13., color))
            .tooltip(|window, cx| {
                Tooltip::new("Sort channels · Watched channel stays first").build(window, cx)
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.focus.focus(window);
                this.monitor.sort_channels_by(column);
                this.channel_scroll
                    .scroll_to_item(0, gpui::ScrollStrategy::Top);
                cx.notify();
            }))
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
            .px(px(GUTTER))
            .pt_4()
            .gap_3()
            .child(display("Channels", 19.))
            .when(channels.is_empty(), |el| {
                el.child(
                    column()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .gap_3()
                        .pb_5()
                        .child(display(
                            if active {
                                "Looking for channels"
                            } else {
                                "No stream selected"
                            },
                            19.,
                        ))
                        .child(label(hint, 14., MUTED)),
                )
            })
            .when(!channels.is_empty(), |el| el.child(label(hint, 13., MUTED)))
            .when_some(self.monitor.switch_error, |el, message| {
                el.child(label(message, 13., GOLD))
            })
            .when(!channels.is_empty(), |el| {
                el.child(
                    channel_line(
                        self.sort_header(ChannelColumn::Channel, cx),
                        self.sort_header(ChannelColumn::Game, cx),
                        "Status",
                        "Drops",
                        self.sort_header(ChannelColumn::Viewers, cx),
                        MUTED,
                    )
                    .h(px(32.))
                    .flex_none()
                    .bg(rgb(PANEL))
                    .child(label("Selection", 12., MUTED).w(px(92.)).text_center()),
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
            label(channel.name.clone(), 13., color).truncate(),
            label(channel.game.clone(), 13., color).truncate(),
            channel.status,
            drops,
            label(viewers, 12., color),
            color,
        )
        .h(px(46.))
        .flex_none()
        .when(channel.watching, |el| el.bg(selection()))
        .child(if eligible {
            label("Switch", 13., ACCENT)
                .font_weight(FontWeight::SEMIBOLD)
                .id(SharedString::from(format!("switch-{id}")))
                .w(px(92.))
                .text_center()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .map(secondary_fill)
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
            .text_center()
            .into_any_element()
        })
    }

    pub(super) fn activity(&self, cx: &Context<Self>) -> Div {
        column()
            .flex_1()
            .min_h_0()
            .px(px(GUTTER))
            .pt_4()
            .gap_3()
            .child(
                row()
                    .gap_3()
                    .child(display("Activity", 19.))
                    .child(label("Newest first · Last 200 events", 12., MUTED))
                    .child(div().flex_1())
                    .when(!self.monitor.entries.is_empty(), |el| {
                        el.child(
                            label("Clear log", 13., ACCENT)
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
            .child(
                row()
                    .h(px(32.))
                    .flex_none()
                    .gap_3()
                    .px_3()
                    .bg(rgb(PANEL))
                    .child(label("Time (UTC)", 12., MUTED).w(px(74.)))
                    .child(label("Event", 12., MUTED)),
            )
            .when(self.monitor.entries.is_empty(), |el| {
                el.child(label("No activity yet.", 13., MUTED).px_3())
            })
            .child(self.monitor_list(
                "activity-rows",
                self.monitor.entries.iter().map(|entry| {
                    row()
                        .flex_none()
                        .border_b_1()
                        .border_color(rgb(LINE))
                        .py_2()
                        .px_3()
                        .gap_3()
                        .child(mono(entry.time.clone(), 12., MUTED).w(px(74.)))
                        .child(label(entry.message.clone(), 13., TEXT).flex_1().min_w_0())
                }),
            ))
    }
}

fn channel_line(
    name: impl IntoElement,
    game: impl IntoElement,
    status: &'static str,
    drops: &'static str,
    viewers: impl IntoElement,
    color: u32,
) -> Div {
    row()
        .w_full()
        .gap_3()
        .px_3()
        .border_b_1()
        .border_color(rgb(LINE))
        .child(div().flex_1().min_w_0().child(name))
        .child(div().flex_1().min_w_0().child(game))
        .child(label(status, 12., color).w(px(72.)))
        .child(label(drops, 12., color).w(px(62.)))
        .child(div().w(px(72.)).child(viewers))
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
