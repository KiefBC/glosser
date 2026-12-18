use super::*;
use crate::{
    inventory::Inventory,
    priorities::{self, Section},
};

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
        .snapshot
        .as_ref()
        .and_then(|snapshot| snapshot.campaigns.iter().find(|campaign| campaign.id == id))
    else {
        return;
    };
    let completed = !campaign.drops.iter().any(|r| !r.claimed && r.required > 0);
    inventory.search("");
    inventory.change_filter(Filter::All);
    if completed {
        inventory.set_show_completed(true);
    }
    if inventory.visible().any(|campaign| campaign.id == id) {
        inventory.selected = Some(id.to_owned());
    }
}

impl Glosser {
    fn live_info(&self, live: &NowMining, cx: &Context<Self>) -> Div {
        let reward = &live.reward;
        let id = live.campaign_id.clone();
        let connected = matches!(
            self.miner,
            Miner::Active {
                connected: true,
                ..
            }
        );
        let detail = format!(
            "{} · {} on {}\n{} · WebSocket {}",
            reward.name,
            live.game,
            live.channel,
            reward.watch_time(),
            if connected { "connected" } else { "offline" }
        );
        let can_reveal = self.editor.is_none()
            && self.inventory.snapshot.as_ref().is_some_and(|snapshot| {
                snapshot
                    .campaigns
                    .iter()
                    .any(|campaign| campaign.id == id && !self.settings.is_excluded(&campaign.game))
            });
        let game = row()
            .flex_1()
            .min_w_0()
            .gap_1()
            .child(label(live.game.clone(), 12., AQUA).truncate());
        let percent = reward_state(reward);
        column()
            .min_w_0()
            .flex_1()
            .gap(px(3.))
            .child(
                row()
                    .id("stream")
                    .gap_1p5()
                    .child(div().size(px(6.)).flex_none().rounded_full().bg(rgb(MINT)))
                    .child(mono("LIVE", 11., MINT).flex_none())
                    .child(label(live.channel.clone(), 12., TEXT).truncate())
                    .when(!connected, |el| {
                        el.child(icon(IconName::TriangleAlert, 13., GOLD))
                    })
                    .tooltip(move |window, cx| Tooltip::new(detail.clone()).build(window, cx)),
            )
            .child(
                label(reward.name.clone(), 16., TEXT)
                    .font_weight(FontWeight::BOLD)
                    .truncate(),
            )
            .child(row().child(if can_reveal {
                game.id("view-current")
                    .cursor_pointer()
                    .child(label("→", 13., AQUA).flex_none())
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
            .child(row().gap_2().child(mono(percent, 11., MINT)).child(label(
                reward.watch_time(),
                12.,
                MUTED,
            )))
    }

    pub(super) fn player(
        &self,
        live: Option<&NowMining>,
        fraction: f32,
        cx: &Context<Self>,
    ) -> Div {
        let active = matches!(self.miner, Miner::Active { .. });
        let ready = priorities::validate(&self.settings, &self.inventory);
        let enabled = active
            || (self.editor.is_none() && self.miner.can_start(&self.inventory) && ready.is_ok());
        let (message, button, tint) = match &self.miner {
            Miner::Stopped => ("Mining stopped", "Start mining", AQUA),
            Miner::Active { status, .. } => (status.as_str(), "Stop mining", MINT),
            Miner::Stopping => ("Ending session…", "Stopping…", GOLD),
            Miner::Failed(message) => (*message, "Start mining", GOLD),
        };
        let mode = priorities::mode_label(self.settings.priority_mode());
        let settings = format!("{mode} · Auto-claim on");
        let info = if let Some(live) = live {
            let art = live
                .reward
                .images
                .iter()
                .find_map(|url| self.artwork.paths.get(url))
                .map(|path| thumbnail(path, 51., 51.).rounded(px(11.)))
                .unwrap_or_else(|| row().child(icon(IconName::Star, 24., MINT)));
            row()
                .flex_1()
                .min_w_0()
                .gap(px(10.))
                .child(ring::gauge(86., fraction, MINT, art))
                .child(self.live_info(live, cx))
                .into_any_element()
        } else {
            let hint = match &self.miner {
                Miner::Stopped if self.inventory.loading => "Checking linked accounts…",
                Miner::Stopped if self.inventory.snapshot.is_none() => "Load inventory to start",
                Miner::Stopped => ready.err().unwrap_or(&settings),
                Miner::Active {
                    connected: false, ..
                } => "WebSocket offline",
                Miner::Active { .. } => "WebSocket connected",
                _ => &settings,
            };
            let detail = format!("{message}\n{hint}");
            column()
                .id("session-message")
                .min_w_0()
                .flex_1()
                .gap_1()
                .child(
                    row()
                        .gap_2()
                        .child(div().flex_none().size(px(7.)).rounded_full().bg(rgb(tint)))
                        .child(
                            label(message.to_owned(), 15., TEXT)
                                .font_weight(FontWeight::BOLD)
                                .truncate(),
                        ),
                )
                .child(label(hint.to_owned(), 12., MUTED))
                .tooltip(move |window, cx| Tooltip::new(detail.clone()).build(window, cx))
                .into_any_element()
        };
        let primary = if !enabled {
            SURFACE
        } else if active {
            PINK
        } else {
            AQUA
        };
        let foreground = if enabled { INK } else { MUTED };
        let hover = if active { 0xffc5d4 } else { HOVER };
        let toggle = if live.is_some() {
            column()
                .w(px(73.))
                .items_center()
                .gap_1()
                .child(
                    row()
                        .size(px(47.))
                        .rounded_full()
                        .justify_center()
                        .bg(rgb(primary))
                        .when(enabled, |el| el.hover(move |el| el.bg(rgb(hover))))
                        .child(playback(active, foreground)),
                )
                .child(label(button, 11., TEXT).font_weight(FontWeight::SEMIBOLD))
        } else {
            row()
                .gap_2()
                .px_3()
                .h(px(36.))
                .rounded_full()
                .bg(rgb(primary))
                .when(enabled, |el| el.hover(move |el| el.bg(rgb(hover))))
                .child(playback(active, foreground))
                .child(label(button, 13., foreground).font_weight(FontWeight::SEMIBOLD))
        };
        let controls = row()
            .gap_2()
            .flex_none()
            .child(
                row()
                    .id("priorities")
                    .justify_center()
                    .size(px(33.))
                    .rounded_full()
                    .cursor_pointer()
                    .bg(rgba(0xb3eaff12))
                    .hover(|el| el.bg(rgb(LINE)))
                    .child(icon(IconName::SortAscending, 17., TEXT))
                    .tooltip(move |window, cx| {
                        Tooltip::new(format!("Priorities · {settings}")).build(window, cx)
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_settings(Section::Priorities, window, cx)
                    })),
            )
            .child(toggle.id("toggle-mining").when(enabled, |el| {
                el.cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_mining(cx)))
            }));
        row()
            .border_1()
            .rounded(px(16.))
            .relative()
            .flex_none()
            .h(px(if live.is_some() { gallery::PLAYER } else { 68. }))
            .mx(px(gallery::GUTTER))
            .mb(px(gallery::GUTTER))
            .px(px(if live.is_some() { 10. } else { 16. }))
            .gap(px(10.))
            .overflow_hidden()
            .bg(gradient(115., 0x23536ac7, 0x111d36e6))
            .border_color(rgba(if live.is_some() {
                0x66ffd780
            } else {
                0x9eeaff4d
            }))
            .when(live.is_some(), |el| el.child(water::swell()))
            .child(info)
            .child(controls)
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
    fn player_shortcut_reveals_the_exact_live_campaign_and_respects_exclusions() {
        let mut inventory = Inventory::default();
        let mut other = campaign("other");
        other.game = "Other game".into();
        other.status = "Upcoming".into();
        inventory.finish(Ok(Dashboard {
            campaigns: vec![other, campaign("active")],
            updated_at: String::new(),
        }));
        inventory.search("other");
        inventory.change_filter(Filter::Upcoming);
        assert_eq!(inventory.selected.as_deref(), Some("other"));
        reveal_current(&mut inventory, "active");
        assert_eq!(inventory.selected.as_deref(), Some("active"));
        assert_eq!(inventory.filter, Filter::All);
        assert!(!inventory.show_completed);
        inventory.set_exclusions(&["Same game".into()].into());
        reveal_current(&mut inventory, "active");
        assert_eq!(inventory.selected.as_deref(), Some("other"));
        assert!(!inventory.show_completed);
    }
}
