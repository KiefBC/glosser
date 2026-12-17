mod account;
mod editor;
mod monitor;
use crate::monitor::Page;

use crate::{
    artwork::Artwork,
    inventory::{progress, Filter},
    mining::Miner,
    model::{Campaign, Reward},
    Glosser,
};
use gpui::{
    canvas, div, img, point, prelude::*, px, relative, Context, Div, FontWeight, ObjectFit,
    PathBuilder, SharedString, StyledImage, Window,
};
use gpui_component::{
    input::Input, scroll::ScrollableElement, spinner::Spinner, tooltip::Tooltip, Icon, IconName,
    Sizable,
};

const INK: u32 = 0x14141b;
const RAIL: u32 = 0x1b1b25;
const SURFACE: u32 = 0x262632;
const LINE: u32 = 0x353542;
const TEXT: u32 = 0xf4f3fb;
const MUTED: u32 = 0xabaaba;
const IRIS: u32 = 0xc0a4ff;
const MINT: u32 = 0x72dfbf;
const GOLD: u32 = 0xffc586;

thread_local! {
    static DARK: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}

pub(super) fn set_dark(dark: bool) {
    DARK.set(dark);
}

fn rgb(color: u32) -> gpui::Rgba {
    if DARK.get() {
        return gpui::rgb(color);
    }
    gpui::rgb(match color {
        INK => 0xffffff,
        RAIL => 0xf6f6fb,
        SURFACE => 0xe9e8f2,
        LINE => 0xd4d3e2,
        TEXT => 0x1d1b2e,
        MUTED => 0x58576b,
        IRIS => 0x643cba,
        MINT => 0x087158,
        GOLD => 0x904c0a,
        0xd1bcff => 0x532ba0,
        0x414151 => 0xd6d5e2,
        0x352b4e => 0xece4ff,
        0x645084 => 0xb4a0df,
        0x352c27 => 0xffeedb,
        0x211e30 => 0xf4efff,
        other => other,
    })
}

fn row() -> Div {
    div().flex().items_center()
}

fn column() -> Div {
    div().flex().flex_col()
}

fn label(text: impl Into<SharedString>, size: f32, color: u32) -> Div {
    div()
        .text_size(px(size))
        .text_color(rgb(color))
        .child(text.into())
}

fn icon(name: IconName, size: f32, color: u32) -> Icon {
    Icon::new(name).size(px(size)).text_color(rgb(color))
}

fn jewel() -> impl IntoElement {
    canvas(
        |_, _, _| (),
        |bounds, _, window, _| {
            let origin = bounds.origin;
            for (color, corners) in [
                (0xe3d4ff, [(0., 7.), (13., 0.), (26., 7.), (13., 14.)]),
                (0xb78aff, [(0., 9.), (12., 15.5), (12., 29.), (0., 21.)]),
                (0x8556e6, [(14., 15.5), (26., 9.), (26., 21.), (14., 29.)]),
            ] {
                let mut path = PathBuilder::fill();
                for (index, (x, y)) in corners.into_iter().enumerate() {
                    let p = origin + point(px(x), px(y));
                    if index == 0 {
                        path.move_to(p);
                    } else {
                        path.line_to(p);
                    }
                }
                path.close();
                if let Ok(path) = path.build() {
                    window.paint_path(path, rgb(color));
                }
            }
        },
    )
    .w(px(26.))
    .h(px(29.))
}

fn status(campaign: &Campaign) -> Div {
    let color = match campaign.status.as_str() {
        "Active" => MINT,
        "Upcoming" => IRIS,
        _ => MUTED,
    };
    row()
        .flex_none()
        .gap_1p5()
        .child(div().size(px(6.)).rounded_full().bg(rgb(color)))
        .child(label(campaign.status.clone(), 12., color))
}

fn reward_color(drop: &Reward) -> u32 {
    if drop.claimed {
        MINT
    } else if drop.claimable {
        GOLD
    } else {
        IRIS
    }
}

fn meter(drop: &Reward, height: f32) -> Div {
    div()
        .flex_1()
        .h(px(height))
        .bg(rgb(0x414151))
        .rounded_full()
        .overflow_hidden()
        .child(
            div()
                .h_full()
                .w(relative(progress(drop)))
                .bg(rgb(reward_color(drop))),
        )
}

fn campaign_row(campaign: &Campaign, selected: bool, cx: &Context<Glosser>) -> impl IntoElement {
    let id = campaign.id.clone();
    let claimed = campaign.drops.iter().filter(|r| r.claimed).count();
    let total = campaign.drops.len();
    column()
        .id(SharedString::from(id.clone()))
        .flex_none()
        .rounded_lg()
        .px_3()
        .py_3()
        .gap_1()
        .cursor_pointer()
        .border_1()
        .border_color(gpui::transparent_black())
        .when(selected, |el| {
            el.bg(rgb(0x352b4e)).border_color(rgb(0x645084))
        })
        .when(!selected, |el| el.hover(|el| el.bg(rgb(SURFACE))))
        .on_click(cx.listener(move |this, _, window, cx| {
            this.focus.focus(window);
            this.inventory.selected = Some(id.clone());
            this.detail_scroll.set_offset(Default::default());
            cx.notify();
        }))
        .child(
            row()
                .gap_2()
                .child(
                    label(campaign.game.clone(), 15., TEXT)
                        .font_weight(FontWeight::SEMIBOLD)
                        .flex_1()
                        .truncate(),
                )
                .child(status(campaign)),
        )
        .child(
            row()
                .gap_2()
                .child(
                    label(campaign.name.clone(), 13., MUTED)
                        .flex_1()
                        .min_w_0()
                        .truncate(),
                )
                .when(!campaign.linked, |el| {
                    el.child(label("Not linked", 11., GOLD).flex_none())
                }),
        )
        .when(total != 0, |el| {
            el.child(
                row()
                    .gap_3()
                    .mt_1()
                    .child(
                        row()
                            .flex_1()
                            .gap(px(2.))
                            .children(campaign.drops.iter().map(|r| meter(r, 4.))),
                    )
                    .child(label(format!("{claimed}/{total} claimed"), 11., MUTED)),
            )
        })
}

fn thumbnail(path: &std::path::Path, width: f32, height: f32) -> Div {
    row()
        .flex_none()
        .w(px(width))
        .h(px(height))
        .rounded_md()
        .overflow_hidden()
        .bg(rgb(SURFACE))
        .child(
            img(path)
                .size_full()
                .object_fit(ObjectFit::Contain)
                .with_fallback(|| {
                    row()
                        .size_full()
                        .justify_center()
                        .child(icon(IconName::Star, 16., MUTED))
                        .into_any_element()
                }),
        )
}

fn reward_row(index: usize, drop: &Reward, art: &Artwork) -> impl IntoElement {
    let color = reward_color(drop);
    let state = if drop.claimed {
        "Claimed".into()
    } else if drop.claimable {
        "Ready to claim".into()
    } else if drop.required > 0 {
        let minutes = i64::from(drop.minutes.clamp(0, drop.required));
        format!("{}%", minutes * 100 / i64::from(drop.required))
    } else {
        "Pending".into()
    };
    let time = if drop.required <= 0 {
        "Watch time unavailable".into()
    } else if drop.claimed || drop.claimable {
        format!("{} min required", drop.required)
    } else {
        drop.watch_time()
    };
    row()
        .id((SharedString::from(drop.id.clone()), index))
        .py_4()
        .gap_4()
        .border_b_1()
        .border_color(rgb(LINE))
        .child(
            column()
                .gap_1()
                .flex_none()
                .items_center()
                .children(
                    drop.images
                        .iter()
                        .filter_map(|url| art.paths.get(url))
                        .map(|path| thumbnail(path, 52., 52.)),
                )
                .when(
                    !drop.images.iter().any(|url| art.paths.contains_key(url)),
                    |el| {
                        el.child(
                            row()
                                .justify_center()
                                .flex_none()
                                .size(px(32.))
                                .rounded_full()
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
                .gap_2()
                .child(
                    row()
                        .gap_3()
                        .child(
                            label(drop.name.clone(), 15., TEXT)
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .font_weight(FontWeight::MEDIUM),
                        )
                        .child(
                            label(state, 13., color)
                                .flex_none()
                                .font_weight(FontWeight::SEMIBOLD),
                        ),
                )
                .child(
                    row()
                        .gap_3()
                        .child(meter(drop, 5.))
                        .child(label(time, 12., MUTED)),
                ),
        )
}

fn details(campaign: &Campaign, art: &Artwork) -> Div {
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
            .cursor_pointer()
            .child(icon(IconName::CircleUser, 15., GOLD))
            .child(label("Account not linked", 13., GOLD).underline())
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
    column()
        .px_8()
        .py_7()
        .gap_2()
        .child(
            row()
                .gap_4()
                .when_some(
                    campaign.cover.as_ref().and_then(|url| art.paths.get(url)),
                    |el, path| el.child(thumbnail(path, 78., 104.)),
                )
                .child(
                    column()
                        .flex_1()
                        .min_w_0()
                        .gap_2()
                        .child(
                            row()
                                .justify_between()
                                .gap_3()
                                .child(
                                    label(campaign.game.clone(), 15., IRIS)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .truncate(),
                                )
                                .child(status(campaign)),
                        )
                        .child(
                            label(campaign.name.clone(), 28., TEXT)
                                .font_weight(FontWeight::BOLD)
                                .line_height(px(34.)),
                        ),
                ),
        )
        .child(
            row()
                .flex_wrap()
                .gap_3()
                .mt_1()
                .child(
                    row()
                        .gap_2()
                        .child(icon(IconName::Calendar, 15., MUTED))
                        .child(label(
                            format!("{deadline} {}", campaign.ends_at),
                            13.,
                            MUTED,
                        )),
                )
                .child(account),
        )
        .child(
            row()
                .justify_between()
                .mt_6()
                .pb_3()
                .border_b_1()
                .border_color(rgb(LINE))
                .child(label("Drops", 18., TEXT).font_weight(FontWeight::SEMIBOLD))
                .when(total > 0, |el| {
                    el.child(label(format!("{claimed} of {total} claimed"), 13., MUTED))
                }),
        )
        .when(ready > 0, |el| {
            el.child(
                row()
                    .mt_2()
                    .gap_2()
                    .rounded_md()
                    .bg(rgb(0x352c27))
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
            el.child(label("No drops are listed for this campaign.", 14., MUTED).mt_3())
        })
        .children(
            campaign
                .drops
                .iter()
                .enumerate()
                .map(|(index, reward)| reward_row(index, reward, art)),
        )
}

impl Glosser {
    fn mining_bar(&self, cx: &Context<Self>) -> Div {
        let active = matches!(self.miner, Miner::Active { .. });
        let ready = crate::priorities::validate(&self.settings, &self.inventory);
        let enabled = active
            || (self.editor.is_none() && self.miner.can_start(&self.inventory) && ready.is_ok());
        let (message, button, tint) = match &self.miner {
            Miner::Stopped => ("Not mining", "Start mining", MUTED),
            Miner::Active { status, .. } => (status.as_str(), "Stop mining", MINT),
            Miner::Stopping => ("Ending session…", "Stopping…", GOLD),
            Miner::Failed(message) => (*message, "Start mining", GOLD),
        };
        let mode = crate::priorities::mode_label(self.settings.priority_mode());
        let heading = "Now mining";
        #[cfg(target_os = "macos")]
        let heading = if self.closes_to_tray() {
            "Now mining  ·  Close to hide, ⌘Q to quit"
        } else {
            heading
        };
        let mut info = column().min_w_0().flex_1().gap_1().child(
            row()
                .gap_2()
                .child(div().size(px(7.)).rounded_full().bg(rgb(tint)))
                .child(label(heading, 12., tint).font_weight(FontWeight::SEMIBOLD)),
        );
        if let Miner::Active {
            current: Some(current),
            ..
        } = &self.miner
        {
            let reward = &current.reward;
            let id = current.campaign_id.clone();
            info = info
                .child(
                    row()
                        .gap_3()
                        .child(
                            label(current.game.clone(), 19., TEXT)
                                .font_weight(FontWeight::BOLD)
                                .truncate(),
                        )
                        .child(label(format!("on {}", current.channel), 13., MUTED).truncate())
                        .when(self.editor.is_none(), |el| {
                            el.child(
                                label("View campaign", 12., IRIS)
                                    .id("view-current")
                                    .flex_none()
                                    .cursor_pointer()
                                    .hover(|el| el.underline())
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.search.update(cx, |state, cx| {
                                            state.set_value("", window, cx)
                                        });
                                        this.monitor.page = Page::Campaigns;
                                        this.inventory.search("");
                                        this.inventory.change_filter(Filter::All);
                                        this.inventory.selected = Some(id.clone());
                                        this.reveal_selection();
                                        cx.notify();
                                    })),
                            )
                        }),
                )
                .child(
                    row()
                        .gap_3()
                        .child(
                            label(reward.name.clone(), 13., TEXT)
                                .max_w(relative(0.5))
                                .truncate(),
                        )
                        .child(meter(reward, 5.))
                        .child(label(reward.watch_time(), 12., MINT).flex_none()),
                );
        } else {
            let hint = match &self.miner {
                Miner::Stopped if self.inventory.loading => "Checking linked accounts…",
                Miner::Stopped if self.inventory.snapshot.is_none() => {
                    "Load your inventory to start"
                }
                Miner::Stopped => ready
                    .err()
                    .unwrap_or("Start to watch one linked game at a time"),
                _ => "Linked games only",
            };
            info = info
                .child(
                    label(message.to_owned(), 17., TEXT)
                        .font_weight(FontWeight::SEMIBOLD)
                        .truncate(),
                )
                .child(label(hint, 13., MUTED).truncate());
        }
        row()
            .h(px(100.))
            .flex_none()
            .px_5()
            .gap_4()
            .bg(rgb(0x211e30))
            .border_b_1()
            .border_color(rgb(LINE))
            .child(info)
            .child(
                column()
                    .flex_none()
                    .items_end()
                    .gap_2()
                    .child(
                        row()
                            .gap_2()
                            .child(
                                row()
                                    .id("priorities")
                                    .h(px(31.))
                                    .px_3()
                                    .rounded_md()
                                    .bg(rgb(SURFACE))
                                    .border_1()
                                    .border_color(rgb(LINE))
                                    .cursor_pointer()
                                    .hover(|el| el.bg(rgb(LINE)))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_settings(
                                            crate::priorities::Section::Priorities,
                                            window,
                                            cx,
                                        )
                                    }))
                                    .child(label("Priorities", 13., IRIS)),
                            )
                            .child(
                                row()
                                    .id("toggle-mining")
                                    .flex_none()
                                    .h(px(31.))
                                    .rounded_md()
                                    .px_4()
                                    .bg(rgb(if !enabled || active { SURFACE } else { IRIS }))
                                    .text_color(rgb(if !enabled {
                                        MUTED
                                    } else if active {
                                        TEXT
                                    } else {
                                        INK
                                    }))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .when(enabled, |el| {
                                        el.cursor_pointer()
                                            .hover(|el| {
                                                el.bg(rgb(if active { LINE } else { 0xd1bcff }))
                                            })
                                            .on_click(
                                                cx.listener(|this, _, _, cx| {
                                                    this.toggle_mining(cx)
                                                }),
                                            )
                                    })
                                    .child(button),
                            ),
                    )
                    .child(label(format!("{mode}  ·  Auto-claim on"), 12., MUTED)),
            )
    }

    fn toolbar(&self, cx: &Context<Self>) -> Div {
        let loading = self.inventory.loading;
        let failed = self.inventory.error.is_some();
        let updated = self.inventory.snapshot.as_ref().map(|s| &s.updated_at);
        let controls = row();
        #[cfg(target_os = "macos")]
        let controls = controls.when(self.desktop.available() && self.panel.is_none(), |el| {
            el.child(
                label("Hide", 13., MUTED)
                    .id("hide-dashboard")
                    .flex_none()
                    .px_2()
                    .py_1()
                    .cursor_pointer()
                    .hover(|el| el.text_color(rgb(TEXT)))
                    .on_click(cx.listener(|_, _, _, cx| cx.hide())),
            )
        });
        row()
            .h(px(66.))
            .flex_none()
            .px_5()
            .gap_3()
            .border_b_1()
            .border_color(rgb(LINE))
            .child(jewel())
            .child(label("Twitch Drops", 19., TEXT).font_weight(FontWeight::BOLD))
            .when_some(
                match &self.miner {
                    Miner::Active { connected, .. } => Some(*connected),
                    _ => None,
                },
                |el, connected| {
                    let (text, color) = if connected {
                        ("WebSocket connected", MINT)
                    } else {
                        ("WebSocket offline", GOLD)
                    };
                    el.child(label(text, 12., color).flex_none())
                },
            )
            .child(div().flex_1())
            .when_some(updated, |el, time| {
                let prefix = if failed { "Last updated" } else { "Updated" };
                el.child(
                    label(format!("{prefix} {time}"), 12., MUTED)
                        .min_w_0()
                        .truncate(),
                )
            })
            .when(
                self.panel.is_none()
                    && self.editor.is_none()
                    && self.source != crate::Source::SignedOut
                    && !loading,
                |el| {
                    el.child(
                        label("Sign out", 13., MUTED)
                            .id("sign-out")
                            .flex_none()
                            .cursor_pointer()
                            .hover(|el| el.text_color(rgb(TEXT)))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.account_action(window, cx)),
                            ),
                    )
                },
            )
            .child(controls.flex_none())
            .when(self.panel.is_none(), |el| {
                el.child(
                    label("Settings", 13., IRIS)
                        .id("settings")
                        .px_3()
                        .py_1()
                        .flex_none()
                        .rounded_md()
                        .bg(rgb(SURFACE))
                        .cursor_pointer()
                        .hover(|el| el.bg(rgb(LINE)))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_settings(crate::priorities::Section::General, window, cx)
                        })),
                )
            })
            .when(
                self.panel.is_none() && self.source != crate::Source::SignedOut,
                |el| {
                    el.child(
                        row()
                            .id("refresh")
                            .flex_none()
                            .rounded_md()
                            .gap_2()
                            .px_3()
                            .h(px(32.))
                            .bg(rgb(SURFACE))
                            .border_1()
                            .border_color(rgb(LINE))
                            .when(!loading && !matches!(self.miner, Miner::Stopping), |el| {
                                el.cursor_pointer()
                                    .hover(|el| el.bg(rgb(LINE)))
                                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))
                                    .child(icon(IconName::Redo, 15., IRIS))
                                    .child(if failed { "Retry" } else { "Refresh" })
                            })
                            .when(!loading && matches!(self.miner, Miner::Stopping), |el| {
                                el.child(label("Refresh", 13., MUTED))
                            })
                            .when(loading, |el| {
                                el.child(Spinner::new().small().color(rgb(IRIS).into()))
                                    .child("Refreshing")
                            }),
                    )
                },
            )
    }

    fn sidebar(&self, visible: &[&Campaign], cx: &Context<Self>) -> Div {
        column()
            .w(px(330.))
            .flex_none()
            .bg(rgb(RAIL))
            .border_r_1()
            .border_color(rgb(LINE))
            .child(
                column()
                    .p_4()
                    .gap_3()
                    .flex_none()
                    .child(
                        row()
                            .justify_between()
                            .child(label("Campaigns", 17., TEXT).font_weight(FontWeight::SEMIBOLD))
                            .child(label(visible.len().to_string(), 13., MUTED)),
                    )
                    .child(
                        Input::new(&self.search)
                            .prefix(icon(IconName::Search, 15., MUTED))
                            .cleanable(true)
                            .text_size(px(13.))
                            .bg(rgb(INK)),
                    )
                    .child(
                        row()
                            .rounded_md()
                            .bg(rgb(INK))
                            .p(px(3.))
                            .justify_between()
                            .children(Filter::OPTIONS.map(|filter| {
                                let selected = filter == self.inventory.filter;
                                row()
                                    .id(filter.label())
                                    .h(px(26.))
                                    .justify_center()
                                    .px_3()
                                    .rounded(px(4.))
                                    .cursor_pointer()
                                    .when(selected, |el| el.bg(rgb(LINE)))
                                    .when(!selected, |el| el.hover(|el| el.bg(rgb(SURFACE))))
                                    .child(label(
                                        filter.label(),
                                        12.,
                                        if selected { TEXT } else { MUTED },
                                    ))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.focus.focus(window);
                                        this.inventory.change_filter(filter);
                                        this.reveal_selection();
                                        cx.notify();
                                    }))
                            })),
                    )
                    .child(
                        row()
                            .id("show-completed")
                            .gap_2()
                            .cursor_pointer()
                            .child(
                                row()
                                    .size(px(15.))
                                    .justify_center()
                                    .rounded(px(3.))
                                    .border_1()
                                    .border_color(rgb(MUTED))
                                    .when(self.inventory.show_completed, |el| {
                                        el.bg(rgb(IRIS)).child(icon(IconName::Check, 13., INK))
                                    }),
                            )
                            .child(label("Show completed", 13., TEXT))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.focus.focus(window);
                                this.inventory
                                    .set_show_completed(!this.inventory.show_completed);
                                this.reveal_selection();
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        column()
                            .id("campaign-list")
                            .size_full()
                            .px_2()
                            .pb_2()
                            .gap_1()
                            .track_scroll(&self.list_scroll)
                            .overflow_y_scroll()
                            .children(
                                visible
                                    .iter()
                                    .map(|c| campaign_row(c, self.inventory.is_selected(c), cx)),
                            ),
                    )
                    .vertical_scrollbar(&self.list_scroll),
            )
    }

    fn empty(&self, filtered: bool, cx: &Context<Self>) -> Div {
        let (symbol, heading, hint) = if filtered
            && self.inventory.filter == Filter::Linked
            && self
                .inventory
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| !snapshot.campaigns.iter().any(|c| c.linked))
        {
            (
                IconName::CircleUser,
                "No linked campaigns",
                "Link a game account on Twitch, then refresh your inventory.",
            )
        } else if filtered {
            (
                IconName::Search,
                "No matching campaigns",
                "Try showing completed campaigns, changing your search or checking Exclusions in Settings.",
            )
        } else if self.inventory.loading {
            (
                IconName::Inbox,
                "Loading inventory",
                "Fetching your Twitch Drops…",
            )
        } else if let Some(message) = self.inventory.error {
            (IconName::TriangleAlert, "Inventory unavailable", message)
        } else {
            (
                IconName::Inbox,
                "No campaigns available",
                "Twitch didn’t return any campaigns. Try refreshing your inventory.",
            )
        };
        column()
            .flex_1()
            .items_center()
            .justify_center()
            .gap_2()
            .p_5()
            .child(icon(symbol, 32., IRIS))
            .child(
                label(heading, 20., TEXT)
                    .font_weight(FontWeight::SEMIBOLD)
                    .mt_2(),
            )
            .child(label(hint, 14., MUTED).text_center())
            .when(filtered, |el| {
                el.child(
                    label("Clear filters", 14., IRIS)
                        .id("clear-filters")
                        .mt_3()
                        .cursor_pointer()
                        .hover(|el| el.underline())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.search
                                .update(cx, |state, cx| state.set_value("", window, cx));
                            this.inventory.change_filter(Filter::All);
                            this.inventory.set_show_completed(true);
                            this.reveal_selection();
                            cx.notify();
                        })),
                )
            })
    }
}

impl Render for Glosser {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let visible: Vec<_> = self.inventory.visible().collect();
        let selected = visible.iter().find(|c| self.inventory.is_selected(c));
        self.artwork.show(selected.copied().filter(|_| {
            self.panel.is_none() && self.editor.is_none() && self.monitor.page == Page::Campaigns
        }));
        let has_data = self
            .inventory
            .snapshot
            .as_ref()
            .is_some_and(|s| !s.campaigns.is_empty());
        column()
            .size_full()
            .bg(rgb(INK))
            .text_color(rgb(TEXT))
            .text_size(px(13.))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .child(self.toolbar(cx))
            .when(
                self.panel.is_none() && self.source != crate::Source::SignedOut,
                |el| {
                    el.child(self.mining_bar(cx))
                        .when(self.editor.is_none(), |el| el.child(self.navigation(cx)))
                },
            )
            .when(
                self.inventory.error.is_some() && self.inventory.snapshot.is_some(),
                |el| {
                    el.child(
                        row()
                            .flex_none()
                            .px_5()
                            .py_2()
                            .gap_2()
                            .bg(rgb(0x352c27))
                            .child(icon(IconName::TriangleAlert, 16., GOLD))
                            .child(label(
                                "Refresh failed. Showing the previous inventory.",
                                13.,
                                GOLD,
                            )),
                    )
                },
            )
            .child(if let Some(editor) = &self.editor {
                self.settings_editor(editor, cx)
            } else if self.panel.is_some() || self.source == crate::Source::SignedOut {
                self.account_view(cx)
            } else if self.monitor.page == Page::Channels {
                self.channel_list(cx)
            } else if self.monitor.page == Page::Activity {
                self.activity(cx)
            } else {
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .when(has_data, |el| el.child(self.sidebar(&visible, cx)))
                    .child(if let Some(campaign) = selected {
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .id("details")
                                    .size_full()
                                    .track_scroll(&self.detail_scroll)
                                    .overflow_y_scroll()
                                    .child(details(campaign, &self.artwork)),
                            )
                            .vertical_scrollbar(&self.detail_scroll)
                    } else {
                        self.empty(has_data, cx)
                    })
            })
    }
}

#[cfg(test)]
mod palette_tests {
    use super::*;
    #[test]
    fn light_and_dark_palettes_keep_text_readable() {
        for dark in [true, false] {
            set_dark(dark);
            let brightness = |color| {
                let c = rgb(color);
                c.r * 0.21 + c.g * 0.72 + c.b * 0.07
            };
            for background in [INK, RAIL, SURFACE] {
                assert_eq!(brightness(TEXT) > brightness(background), dark);
                for foreground in [TEXT, MUTED, IRIS, GOLD, MINT] {
                    assert!((brightness(foreground) - brightness(background)).abs() > 0.35);
                }
            }
        }
    }
}
