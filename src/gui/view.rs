mod account;
mod details;
mod editor;
mod gallery;
mod monitor;
mod player;
mod rail;
mod ring;
mod water;

pub(crate) use ring::Motion;
use water::{glass, gradient};

use crate::monitor::Page;
pub(crate) use gallery::neighbor;

use crate::{
    artwork::Artwork,
    inventory::{progress, Filter},
    mining::{Miner, NowMining},
    model::{Campaign, Reward},
    Glosser,
};
use gpui::{
    canvas, div, img, point, prelude::*, px, relative, rgb, rgba, Animation, AnimationExt, Context,
    Div, FontWeight, ObjectFit, PathBuilder, SharedString, StyledImage, Window,
};
use gpui_component::{
    input::Input, scroll::ScrollableElement, spinner::Spinner, tooltip::Tooltip, Icon, IconName,
    Sizable,
};

const INK: u32 = 0x07131f;
const RAIL: u32 = 0x0b1c2b;
const SURFACE: u32 = 0x1b3447;
const LINE: u32 = 0x305064;
const TEXT: u32 = 0xf1faff;
const MUTED: u32 = 0xa8c1d2;
const AQUA: u32 = 0x72e8ff;
const HOVER: u32 = 0xb2f7ff;
const SELECTED: u32 = 0x134053;
const VIOLET: u32 = 0xc0b8ff;
const PINK: u32 = 0xff9fba;
const MINT: u32 = 0x62f3bf;
const GOLD: u32 = 0xffce88;

fn current(miner: &Miner) -> Option<&NowMining> {
    match miner {
        Miner::Active { current, .. } => current.as_deref(),
        _ => None,
    }
}

fn live_reward<'a>(campaign: &Campaign, live: Option<&'a NowMining>) -> Option<&'a Reward> {
    live.filter(|s| s.campaign_id == campaign.id)
        .map(|s| &s.reward)
}

fn shown_reward<'a>(drop: &'a Reward, live: Option<&'a Reward>) -> &'a Reward {
    live.filter(|r| r.id == drop.id).unwrap_or(drop)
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
        .line_height(px((size * 1.35).round()))
        .text_color(rgb(color))
        .child(text.into())
}

fn icon(name: IconName, size: f32, color: u32) -> Icon {
    Icon::new(name).size(px(size)).text_color(rgb(color))
}

fn display(text: impl Into<SharedString>, size: f32) -> Div {
    label(text, size, TEXT)
        .font_weight(FontWeight::EXTRA_BOLD)
        .line_height(px(size * 1.16))
}

fn mono(text: impl Into<SharedString>, size: f32, color: u32) -> Div {
    label(text, size, color)
        .font_family(if cfg!(target_os = "macos") {
            "Menlo"
        } else {
            "monospace"
        })
        .font_weight(FontWeight::SEMIBOLD)
}

fn status(
    campaign: &Campaign,
    countdown: Option<(crate::model::deadlines::Urgency, String)>,
) -> Div {
    use crate::model::deadlines::Urgency;
    let (text, color) = match countdown {
        Some((urgency, text)) => (
            text,
            match urgency {
                Urgency::Day => 0xffdb70,
                Urgency::Hours => 0xffa05c,
                Urgency::Minutes => 0xff777e,
            },
        ),
        None => (
            campaign.status.clone(),
            match campaign.status.as_str() {
                "Active" => MINT,
                "Upcoming" => VIOLET,
                _ => MUTED,
            },
        ),
    };
    row()
        .flex_none()
        .gap_1p5()
        .child(div().size(px(6.)).rounded_full().bg(rgb(color)))
        .child(
            label(text, 11., color)
                .font_weight(FontWeight::BOLD)
                .line_height(px(15.)),
        )
}

fn reward_state(drop: &Reward) -> String {
    if drop.claimed {
        "Claimed".into()
    } else if drop.claimable {
        "Ready to claim".into()
    } else if drop.required > 0 {
        let minutes = i64::from(drop.minutes.clamp(0, drop.required));
        format!("{}%", minutes * 100 / i64::from(drop.required))
    } else {
        "Pending".into()
    }
}

fn reward_color(drop: &Reward) -> u32 {
    if drop.claimed {
        MINT
    } else if drop.claimable {
        GOLD
    } else {
        AQUA
    }
}

fn meter(drop: &Reward, height: f32) -> Div {
    div()
        .flex_1()
        .h(px(height))
        .bg(rgb(0x365165))
        .rounded_full()
        .overflow_hidden()
        .child(
            div()
                .h_full()
                .w(relative(progress(drop)))
                .bg(rgb(reward_color(drop))),
        )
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

impl Glosser {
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
            .child(
                row()
                    .size(px(68.))
                    .rounded(px(18.))
                    .justify_center()
                    .bg(rgb(SURFACE))
                    .child(icon(symbol, 30., VIOLET)),
            )
            .child(
                label(heading, 20., TEXT)
                    .font_weight(FontWeight::SEMIBOLD)
                    .mt_2(),
            )
            .child(label(hint, 14., MUTED).text_center())
            .when(filtered, |el| {
                el.child(
                    label("Clear filters", 14., AQUA)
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        let layout = gallery::Layout::new(viewport.width.into(), viewport.height.into());
        if self.gallery_columns != layout.columns {
            self.gallery_columns = layout.columns;
            self.reveal_row();
        }
        let signed_in = self.panel.is_none() && self.source != crate::Source::SignedOut;
        let library = signed_in && self.editor.is_none() && self.monitor.page == Page::Campaigns;
        let visible: Vec<_> = if library {
            self.inventory.visible().collect()
        } else {
            Vec::new()
        };
        let selected = visible
            .iter()
            .copied()
            .find(|c| self.inventory.is_selected(c));
        let live = current(&self.miner).filter(|_| signed_in);
        let fraction = self.gauge.frame(live, window);
        let current_art = live.and_then(|s| s.reward.images.first());
        let preload = layout.preload(&self.list_scroll, viewport.height.into(), visible.len());
        self.artwork.show(selected, &visible[preload], current_art);
        let has_data = self
            .inventory
            .snapshot
            .as_ref()
            .is_some_and(|s| !s.campaigns.is_empty());
        let content = column()
            .flex_1()
            .min_w_0()
            .h_full()
            .when(
                self.inventory.error.is_some() && self.inventory.snapshot.is_some(),
                |el| {
                    el.child(
                        row()
                            .flex_none()
                            .px_5()
                            .py_2()
                            .gap_2()
                            .bg(rgb(0x3b2c26))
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
            } else if has_data {
                self.gallery(&visible, layout, cx)
            } else {
                self.empty(false, cx)
            })
            .when(signed_in, |el| el.child(self.player(live, fraction, cx)));
        div()
            .relative()
            .flex()
            .size_full()
            .overflow_hidden()
            .bg(gradient(145., 0x12394aff, 0x07121fff))
            .text_color(rgb(TEXT))
            .text_size(px(13.))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .child(water::swell())
            .child(self.rail(signed_in, cx))
            .child(content)
            .when(library, |el| {
                el.child(self.details(selected, live, layout.detail))
            })
    }
}

#[cfg(test)]
mod palette_tests {
    use super::*;
    #[test]
    fn cove_text_stands_out_on_each_surface() {
        let luminance = |color| {
            let c = rgb(color);
            let linear = |x: f32| {
                if x <= 0.04045 {
                    x / 12.92
                } else {
                    ((x + 0.055) / 1.055).powf(2.4)
                }
            };
            linear(c.r) * 0.2126 + linear(c.g) * 0.7152 + linear(c.b) * 0.0722
        };
        for background in [INK, RAIL, SURFACE, SELECTED] {
            for foreground in [TEXT, MUTED, AQUA, GOLD, MINT, VIOLET, PINK] {
                assert!((luminance(foreground) + 0.05) / (luminance(background) + 0.05) >= 4.5);
            }
        }
    }
}
