use super::*;
use crate::{inventory::Inventory, mining::ChannelRow, priorities};
use gpui_component::{
    button::{Button, ButtonVariants},
    menu::{DropdownMenu, PopupMenuItem},
    notification::Notification,
    WindowExt,
};
use twitch_miner::constants::PriorityMode;

fn playback(active: bool, color: u32) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let mut shape = PathBuilder::fill();
            let p = |x, y| bounds.origin + point(px(x), px(y));
            if active {
                shape.add_polygon(&[p(2., 2.), p(12., 2.), p(12., 12.), p(2., 12.)], true);
            } else {
                shape.add_polygon(&[p(2., 0.5), p(13., 7.), p(2., 13.5)], true);
            }
            if let Ok(shape) = shape.build() {
                window.paint_path(shape, rgb(color));
            }
        },
    )
    .size(px(14.))
}

fn reveal_current(inventory: &mut Inventory, id: &str) {
    let Some(campaign) = inventory
        .snapshot()
        .and_then(|snapshot| snapshot.campaigns.iter().find(|campaign| campaign.id == id))
    else {
        return;
    };
    let completed = !campaign.has_pending_drops();
    inventory.search("");
    inventory.change_filter(Filter::All);
    if completed {
        inventory.set_show_completed(true);
    }
    if inventory.visible().any(|campaign| campaign.id == id) {
        inventory.selected = Some(id.to_owned());
    }
}

fn indicator(text: &'static str, tint: u32) -> Div {
    row()
        .gap_2()
        .child(div().size(px(7.)).rounded_full().bg(rgb(tint)))
        .child(mono(text, 11., tint))
}

fn separator(height: f32) -> Div {
    div().flex_none().w(px(1.)).h(px(height)).bg(rgb(LINE))
}

fn readout(name: &'static str, value: impl Into<SharedString>, color: u32) -> Div {
    row()
        .gap_2()
        .flex_none()
        .child(label(name, 12., MUTED))
        .child(label(value, 12., color).font_weight(FontWeight::SEMIBOLD))
}

fn online_count(channels: &[ChannelRow]) -> String {
    if channels.is_empty() {
        return "—".into();
    }
    let online = channels.iter().filter(|r| r.viewers.is_some()).count();
    format!("{online} of {}", channels.len())
}

impl Glosser {
    fn live_info(&self, live: &NowMining, fraction: f32, cx: &Context<Self>) -> Div {
        let id = live.campaign_id.clone();
        let campaign = self
            .inventory
            .snapshot()
            .and_then(|snapshot| snapshot.campaigns.iter().find(|campaign| campaign.id == id));
        let can_reveal = self.editor.is_none()
            && campaign.is_some_and(|campaign| !self.settings.is_excluded(&campaign.game));
        let title = format!("{} · {}\n{}", live.channel, live.game, live.reward.name);
        let game = row().min_w_0().gap_1().child(
            label(
                live.game.clone(),
                13.,
                if can_reveal { ACCENT } else { MUTED },
            )
            .truncate(),
        );
        let source = column()
            .id("stream")
            .w(relative(0.31))
            .flex_none()
            .gap(px(3.))
            .child(indicator("MINING", MINT))
            .child(display(live.channel.clone(), 22.).truncate())
            .child(row().child(if can_reveal {
                game.id("view-current")
                    .cursor_pointer()
                    .child(label("→", 13., ACCENT).flex_none())
                    .hover(|el| el.underline())
                    .tooltip(|window, cx| Tooltip::new("View current campaign").build(window, cx))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.focus.focus(window);
                        this.search
                            .update(cx, |state, cx| state.set_value("", window, cx));
                        this.monitor.page = Page::Campaigns;
                        reveal_current(&mut this.inventory, &id);
                        this.reveal_selection();
                        cx.notify();
                    }))
                    .into_any_element()
            } else {
                game.into_any_element()
            }))
            .tooltip(move |window, cx| Tooltip::new(title.clone()).build(window, cx));
        row()
            .min_w_0()
            .flex_1()
            .gap(px(GUTTER))
            .child(source)
            .child(separator(52.))
            .child(
                row()
                    .min_w_0()
                    .flex_1()
                    .gap_3()
                    .when_some(
                        live.reward
                            .images
                            .iter()
                            .find_map(|url| self.artwork.paths.get(url)),
                        |el, path| el.child(thumbnail(path, 48., 48.)),
                    )
                    .child(Self::live_progress(live, campaign, fraction)),
            )
    }

    fn live_progress(
        live: &NowMining,
        campaign: Option<&Campaign>,
        fraction: f32,
    ) -> impl IntoElement {
        let reward = &live.reward;
        let now = chrono::Utc::now();
        let countdown =
            campaign.and_then(|c| c.countdown_until(now, reward.ends_at).map(|time| (c, time)));
        let warning = campaign.and_then(|c| c.live_time_warning(now, reward));
        let mut tooltip = format!("{} · {}", reward.name, reward.watch_time());
        if let Some(message) = &warning {
            tooltip.push('\n');
            tooltip.push_str(message);
        }
        column()
            .id("watch-progress")
            .min_w_0()
            .flex_1()
            .gap_2()
            .child(
                row()
                    .gap_3()
                    .child(
                        label(reward.name.clone(), 15., TEXT)
                            .font_weight(FontWeight::SEMIBOLD)
                            .min_w_0()
                            .flex_1()
                            .truncate(),
                    )
                    .child(mono(reward_state(reward), 14., MINT).flex_none()),
            )
            .child(
                div()
                    .h(px(6.))
                    .rounded(px(2.))
                    .bg(rgb(TRACK))
                    .overflow_hidden()
                    .child(div().h_full().w(relative(fraction)).bg(rgb(MINT))),
            )
            .child(
                row()
                    .justify_between()
                    .gap_2()
                    .child(mono(reward.watch_time(), 12., MUTED).truncate())
                    .child(
                        row()
                            .flex_none()
                            .gap_1()
                            .when(warning.is_some(), |el| {
                                el.child(icon(IconName::TriangleAlert, 14., RED))
                                    .when(countdown.is_none(), |el| {
                                        el.child(label("Insufficient time", 12., RED))
                                    })
                            })
                            .when_some(countdown, |el, (campaign, time)| {
                                el.child(status(campaign, Some(time)))
                            }),
                    ),
            )
            .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
    }

    fn session_status(&self, validation: Option<&'static str>) -> Div {
        let (state, tint, heading, hint) = match &self.miner {
            Miner::Stopped => {
                let hint = if self.inventory.loading {
                    "Checking linked accounts…"
                } else if self.inventory.snapshot().is_none() {
                    "Load inventory to start mining."
                } else if let Some(reason) = validation {
                    reason
                } else if self.editor.is_some() {
                    "Close settings to start mining."
                } else {
                    "Start mining to find a stream using your saved priorities."
                };
                ("SESSION", MUTED, "Mining stopped", hint)
            }
            Miner::Active { status, .. } => (
                "SESSION ACTIVE",
                MUTED,
                status.as_str(),
                "Automatic stream selection follows your saved priorities.",
            ),
            Miner::Stopping => (
                "SESSION",
                GOLD,
                "Ending session…",
                "Waiting for the miner to stop.",
            ),
            Miner::Failed(message) => ("SESSION ERROR", RED, "Mining stopped", *message),
        };
        let detail = format!("{heading}\n{hint}");
        row()
            .flex_1()
            .min_w_0()
            .gap(px(GUTTER))
            .child(
                column()
                    .id("session-message")
                    .min_w_0()
                    .flex_1()
                    .gap(px(3.))
                    .child(indicator(state, tint))
                    .child(display(heading.to_owned(), 21.).truncate())
                    .child(
                        label(hint.to_owned(), 13., if tint == RED { RED } else { MUTED })
                            .truncate(),
                    )
                    .tooltip(move |window, cx| Tooltip::new(detail.clone()).build(window, cx)),
            )
            .when_some(self.inventory.snapshot(), |el, snapshot| {
                let linked = snapshot
                    .campaigns
                    .iter()
                    .filter(|c| c.linked && !self.settings.is_excluded(&c.game));
                let active = linked.clone().filter(|c| c.status == "Active").count();
                let upcoming = linked.filter(|c| c.status == "Upcoming").count();
                el.child(separator(44.)).child(
                    column()
                        .flex_none()
                        .gap_1()
                        .child(label("Linked campaigns", 12., MUTED))
                        .child(
                            label(
                                format!("{active} active  ·  {upcoming} upcoming"),
                                13.,
                                TEXT,
                            )
                            .font_weight(FontWeight::SEMIBOLD),
                        ),
                )
            })
    }

    pub(super) fn session(
        &self,
        live: Option<&NowMining>,
        fraction: f32,
        layout: campaigns::Layout,
        cx: &Context<Self>,
    ) -> Div {
        let active = matches!(self.miner, Miner::Active { .. });
        let ready = priorities::validate(&self.settings, &self.inventory);
        let enabled = active
            || (self.editor.is_none() && self.miner.can_start(&self.inventory) && ready.is_ok());
        let (title, fg) = if active {
            ("Stop mining", RED)
        } else if enabled {
            ("Start mining", ACTION_INK)
        } else if matches!(self.miner, Miner::Stopping) {
            ("Stopping…", MUTED)
        } else {
            ("Start mining", MUTED)
        };
        let toggle = row()
            .id("toggle-mining")
            .h(px(34.))
            .w(px(134.))
            .gap_2()
            .rounded(px(6.))
            .justify_center()
            .when(!enabled, |el| el.bg(rgb(SURFACE)))
            .when(active, |el| {
                el.bg(rgb(ERROR_BG))
                    .border_1()
                    .border_color(rgb(0x684047))
                    .hover(|el| el.bg(rgb(0x503137)))
            })
            .when(enabled && !active, primary_fill)
            .when(enabled, |el| {
                el.cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_mining(cx)))
            })
            .child(playback(active, fg))
            .child(label(title, 13., fg).font_weight(FontWeight::SEMIBOLD));
        row()
            .flex_none()
            .h(px(layout.session_height))
            .px(px(GUTTER))
            .gap(px(GUTTER))
            .bg(rgb(SESSION))
            .child(match live {
                Some(live) => self.live_info(live, fraction, cx),
                None => self.session_status(ready.err()),
            })
            .child(
                column()
                    .flex_none()
                    .items_center()
                    .gap_1p5()
                    .child(toggle)
                    .child(label(
                        if self.settings.auto_claim() {
                            "Auto-claim on"
                        } else {
                            "Auto-claim off"
                        },
                        12.,
                        MUTED,
                    )),
            )
    }

    fn choose_mode(&mut self, mode: PriorityMode, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing {
            return;
        }
        if let Some(editor) = &mut self.editor {
            editor.draft.set_priority_mode(mode);
            editor.error = None;
        } else if self.settings.priority_mode() != mode {
            match self
                .miner
                .change_mode(&mut self.settings, &self.inventory, mode)
            {
                Ok(()) => {
                    window.remove_notification::<PriorityMode>(cx);
                    self.monitor.log(format!(
                        "Mining mode changed to {}.",
                        priorities::mode_label(mode)
                    ));
                }
                Err(message) => {
                    self.monitor.log(message);
                    window.push_notification(
                        Notification::error(message)
                            .id::<PriorityMode>()
                            .title("Mode unchanged"),
                        cx,
                    );
                }
            }
        }
        cx.notify();
    }

    fn mode_menu(&self, cx: &Context<Self>) -> impl IntoElement {
        let (title, selected, hint) = match &self.editor {
            Some(editor) => (
                "Draft mode",
                editor.draft.priority_mode(),
                "Change the draft mode. Save & apply to use it.",
            ),
            None => ("Mode", self.settings.priority_mode(), "Change mining mode"),
        };
        let view = cx.weak_entity();
        let focus = self.focus.clone();
        Button::new("mining-mode")
            .ghost()
            .small()
            .compact()
            .cursor_pointer()
            .child(readout(title, priorities::mode_label(selected), ACCENT))
            .child(icon(IconName::ChevronDown, 14., ACCENT))
            .tooltip(hint)
            .dropdown_menu(move |menu, _, _| {
                let menu = menu.action_context(focus.clone());
                priorities::MODES.into_iter().fold(menu, |menu, mode| {
                    let view = view.clone();
                    menu.item(
                        PopupMenuItem::new(priorities::mode_label(mode))
                            .checked(selected == mode)
                            .on_click(move |_, window, cx| {
                                let _ =
                                    view.update(cx, |this, cx| this.choose_mode(mode, window, cx));
                            }),
                    )
                })
            })
    }

    pub(super) fn health(&self, cx: &Context<Self>) -> Div {
        let (connection, color) = match &self.miner {
            Miner::Active {
                connected: true, ..
            } => ("Connected", MINT),
            Miner::Active { .. } => ("Offline", GOLD),
            _ => ("Inactive", MUTED),
        };
        let count = online_count(&self.monitor.channels);
        let updated = self
            .inventory
            .snapshot()
            .map_or("—", |s| s.updated_at.as_str());
        let refresh = if self.inventory.error.is_some() {
            "Retry"
        } else {
            "Refresh"
        };
        let refresh_hint = format!("{refresh} inventory · Last updated {updated}");
        row()
            .flex_none()
            .h(px(HEALTH_HEIGHT))
            .px(px(GUTTER))
            .justify_between()
            .bg(rgb(PANEL))
            .border_b_1()
            .border_color(rgb(LINE))
            .child(
                row()
                    .gap_2()
                    .child(icon(IconName::Globe, 14., MUTED))
                    .child(readout("WebSocket", connection, color)),
            )
            .child(separator(14.))
            .child(readout("Channels online", count, TEXT))
            .child(separator(14.))
            .child(self.mode_menu(cx))
            .child(separator(14.))
            .child(
                row()
                    .id("refresh")
                    .gap_2()
                    .h_full()
                    .child(readout("Inventory", updated.to_owned(), TEXT))
                    .when(self.inventory.loading, |el| {
                        el.child(Spinner::new().small().color(rgb(ACCENT).into()))
                    })
                    .when(!self.inventory.loading, |el| {
                        el.child(icon(IconName::Redo, 14., ACCENT)).when(
                            !matches!(self.miner, Miner::Stopping),
                            |el| {
                                el.cursor_pointer()
                                    .hover(|el| el.underline())
                                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))
                            },
                        )
                    })
                    .tooltip(move |window, cx| {
                        Tooltip::new(refresh_hint.clone()).build(window, cx)
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Dashboard;

    fn campaign(id: &str) -> Campaign {
        Campaign {
            id: id.into(),
            name: id.into(),
            game: "Same game".into(),
            cover: None,
            status: "Active".into(),
            linked: true,
            link_url: String::new(),
            starts_at: chrono::DateTime::<chrono::Utc>::MIN_UTC,
            ends_at: chrono::DateTime::<chrono::Utc>::MAX_UTC,
            drops: vec![Reward {
                id: "reward".into(),
                name: "Badge".into(),
                images: vec![],
                minutes: 15,
                required: 60,
                claimed: false,
                claimable: false,
                estimated: false,
                ..Default::default()
            }],
        }
    }

    #[test]
    fn selection_does_not_imply_mining_or_borrow_another_campaigns_progress() {
        let selected = campaign("selected");
        let mut active = campaign("active");
        let mut other = active.drops[0].clone();
        other.id = "another".into();
        active.drops.push(other);
        let live = NowMining {
            game: active.game.clone(),
            campaign_id: active.id.clone(),
            channel: "Channel".into(),
            reward: Reward {
                minutes: 45,
                ..active.drops[0].clone()
            },
        };
        for miner in [Miner::Stopped, Miner::Stopping, Miner::Failed("failed")] {
            assert!(live_reward(&selected, current(&miner)).is_none());
        }
        let browsing = live_reward(&selected, Some(&live));
        assert!(browsing.is_none());
        assert_eq!(progress(shown_reward(&selected.drops[0], browsing)), 0.25);
        let watching = live_reward(&active, Some(&live));
        assert_eq!(progress(shown_reward(&active.drops[0], watching)), 0.75);
        assert_eq!(progress(shown_reward(&active.drops[1], watching)), 0.25);
        assert_eq!(progress(&active.drops[0]), 0.25);
    }

    #[test]
    fn session_shortcut_reveals_the_exact_live_campaign_and_respects_exclusions() {
        let mut inventory = Inventory::default();
        let mut other = campaign("other");
        other.game = "Other game".into();
        other.status = "Upcoming".into();
        inventory.finish(Ok(Dashboard {
            campaigns: vec![other, campaign("active")],
            history: Default::default(),
            updated_at: String::new(),
        }));
        inventory.search("other");
        inventory.change_filter(Filter::Upcoming);
        assert_eq!(inventory.selected.as_deref(), Some("other"));
        reveal_current(&mut inventory, "active");
        assert_eq!(inventory.selected.as_deref(), Some("active"));
        assert_eq!(inventory.filter(), Filter::All);
        assert!(!inventory.show_completed());
        inventory.set_exclusions(&["Same game".into()].into());
        reveal_current(&mut inventory, "active");
        assert_eq!(inventory.selected.as_deref(), Some("other"));
        assert!(!inventory.show_completed());
    }

    #[test]
    fn availability_distinguishes_no_channels_from_offline_and_zero_viewers() {
        let mut channel = ChannelRow {
            id: 1,
            name: "Channel".into(),
            game: "Game".into(),
            status: "Offline",
            viewers: None,
            drops: false,
            watching: false,
            eligible: false,
        };
        assert_eq!(online_count(&[]), "—");
        assert_eq!(online_count(&[channel.clone()]), "0 of 1");
        channel.status = "Online";
        channel.viewers = Some(0);
        assert_eq!(online_count(&[channel]), "1 of 1");
    }
}
