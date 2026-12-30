mod account;
mod campaigns;
mod details;
mod editor;
mod history;
mod identity;
mod monitor;
mod motion;
mod navigation;
mod session;
mod water;

pub(crate) use campaigns::neighbor;
pub(crate) use motion::Motion;

use crate::monitor::Page;
use crate::{
    artwork::Artwork,
    inventory::{progress, Filter},
    mining::{Miner, NowMining},
    model::{Campaign, Reward},
    Glosser,
};
use gpui::{
    canvas, div, img, linear_color_stop, linear_gradient, point, prelude::*, px, relative, rgb,
    rgba, Background, Context, Div, FontWeight, ObjectFit, PathBuilder, Rgba, SharedString,
    StyledImage, Window,
};
use gpui_component::{
    input::Input, scroll::ScrollableElement, spinner::Spinner, tooltip::Tooltip, Icon, IconName,
    Sizable,
};

const INK: u32 = 0x101115;
const PANEL: u32 = 0x16171c;
const SESSION: u32 = 0x1d1e25;
const SURFACE: u32 = 0x282930;
const LINE: u32 = 0x33353f;
const TRACK: u32 = 0x494b58;
const TEXT: u32 = 0xf2f2f5;
const MUTED: u32 = 0xb0b2bf;
const ACCENT: u32 = 0x93bfff;
const ACTION_INK: u32 = 0x0a0b0f;
const ACTION: [u32; 2] = [0xd7ecf4, 0x4577d2];
const HIGHLIGHT: [u32; 2] = [0xeffaff, 0x6da4f4];
const RED: u32 = 0xff9e9e;
const MINT: u32 = 0x79dfb8;
const GOLD: u32 = 0xf3c27f;
const WARNING_BG: u32 = 0x362c22;
const ERROR_BG: u32 = 0x37252a;
const GUTTER: f32 = 20.;
const HEADER_HEIGHT: f32 = 48.;
const HEALTH_HEIGHT: f32 = 36.;

fn gradient([start, end]: [Rgba; 2]) -> Background {
    linear_gradient(
        115.,
        linear_color_stop(start, 0.),
        linear_color_stop(end, 1.),
    )
}

fn selection_colors() -> [Rgba; 2] {
    // Soften the deeper Blue Crossing stops so muted row text stays legible.
    [rgba(0x1a42ac99), rgba(0x1334954d)].map(|tint| rgb(SESSION).blend(tint))
}

fn selection() -> Background {
    gradient(selection_colors())
}

fn primary_fill(button: gpui::Stateful<Div>) -> gpui::Stateful<Div> {
    button
        .bg(gradient(ACTION.map(rgb)))
        .hover(|el| el.bg(gradient(HIGHLIGHT.map(rgb))))
}

fn secondary_fill(button: gpui::Stateful<Div>) -> gpui::Stateful<Div> {
    button.bg(rgb(SURFACE)).hover(|el| el.bg(rgb(LINE)))
}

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

fn search_input(state: &gpui::Entity<gpui_component::input::InputState>) -> Input {
    Input::new(state)
        .prefix(icon(IconName::Search, 15., MUTED))
        .cleanable(true)
        .text_size(px(13.))
        .bg(rgb(PANEL))
}

fn display(text: impl Into<SharedString>, size: f32) -> Div {
    label(text, size, TEXT)
        .font_weight(FontWeight::SEMIBOLD)
        .line_height(px(size * 1.16))
}

fn mono(text: impl Into<SharedString>, size: f32, color: u32) -> Div {
    label(text, size, color)
        .font_family(if cfg!(target_os = "macos") {
            "Menlo"
        } else if cfg!(windows) {
            "Consolas"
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
                Urgency::Day => GOLD,
                Urgency::Hours => 0xffac80,
                Urgency::Minutes => RED,
            },
        ),
        None => (
            campaign.status.clone(),
            if campaign.status == "Upcoming" {
                ACCENT
            } else {
                MUTED
            },
        ),
    };
    label(text, 12., color)
        .flex_none()
        .font_weight(FontWeight::SEMIBOLD)
        .line_height(px(15.))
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

fn completed_reward_color(drop: &Reward) -> Option<u32> {
    if drop.claimed {
        Some(MINT)
    } else if drop.claimable {
        Some(GOLD)
    } else {
        None
    }
}

fn meter(drop: &Reward) -> Div {
    let fill = match completed_reward_color(drop) {
        Some(color) => rgb(color).into(),
        None => gradient(HIGHLIGHT.map(rgb)),
    };
    div()
        .flex_1()
        .h(px(4.))
        .bg(rgb(TRACK))
        .rounded(px(2.))
        .overflow_hidden()
        .child(div().h_full().w(relative(progress(drop))).bg(fill))
}

fn thumbnail(path: &std::path::Path, width: f32, height: f32) -> Div {
    row()
        .flex_none()
        .w(px(width))
        .h(px(height))
        .rounded(px(4.))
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
                        .child(icon(IconName::Inbox, 16., MUTED))
                        .into_any_element()
                }),
        )
}

impl Glosser {
    fn empty(&self, filtered: bool, cx: &Context<Self>) -> Div {
        let (symbol, heading, hint) = if filtered
            && self.inventory.filter() == Filter::Linked
            && self
                .inventory
                .snapshot()
                .is_some_and(|snapshot| !snapshot.campaigns.iter().any(|c| c.linked))
        {
            (
                IconName::CircleUser,
                "No linked campaigns",
                "Link a game account on Twitch, then refresh your inventory.",
            )
        } else if filtered && !self.inventory.has_filters() {
            (
                IconName::Inbox,
                "No pending campaigns",
                "Check the Completed and Expired tabs or review Exclusions in Settings.",
            )
        } else if filtered {
            (
                IconName::Search,
                "No matching campaigns",
                "Try another tab or search term, or check Exclusions in Settings.",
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
            .px_5()
            .child(icon(symbol, 23., MUTED))
            .child(
                label(heading, 17., TEXT)
                    .font_weight(FontWeight::SEMIBOLD)
                    .mt_2(),
            )
            .child(label(hint, 13., MUTED).text_center().max_w(px(400.)))
            .when(
                !filtered
                    && self.inventory.error.is_some()
                    && !self.inventory.loading
                    && !matches!(self.miner, Miner::Stopping),
                |el| {
                    el.child(
                        label("Retry refresh", 13., ACCENT)
                            .id("retry-inventory")
                            .mt_2()
                            .cursor_pointer()
                            .hover(|el| el.underline())
                            .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                    )
                },
            )
            .when(filtered && self.inventory.has_filters(), |el| {
                el.child(
                    label("Clear filters", 13., ACCENT)
                        .id("clear-filters")
                        .mt_3()
                        .cursor_pointer()
                        .hover(|el| el.underline())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.search
                                .update(cx, |state, cx| state.set_value("", window, cx));
                            this.inventory.clear_filters();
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
        let padding = gpui_component::window_paddings(window);
        let client_title = cfg!(target_os = "linux")
            && matches!(
                window.window_decorations(),
                gpui::Decorations::Client { .. }
            )
            && !window.is_fullscreen();
        let width = viewport.width - padding.left - padding.right;
        let height = viewport.height
            - padding.top
            - padding.bottom
            - if client_title {
                gpui_component::TITLE_BAR_HEIGHT
            } else {
                px(0.)
            };
        let layout = campaigns::Layout::new(width.into(), height.into());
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
        let preload = layout.preload(&self.list_scroll, visible.len());
        self.artwork.show(selected, &visible[preload], current_art);
        let has_data = self
            .inventory
            .snapshot()
            .is_some_and(|s| !s.campaigns.is_empty());
        let page = if let Some(editor) = &self.editor {
            self.settings_editor(editor, cx)
        } else if !signed_in {
            self.account_view(cx)
        } else if self.monitor.page == Page::Channels {
            self.channel_list(cx)
        } else if self.monitor.page == Page::Activity {
            self.activity(cx)
        } else if self.monitor.page == Page::History {
            self.history(cx)
        } else if has_data {
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .child(self.campaigns(&visible, cx))
                .child(self.details(selected, live, layout.detail))
        } else {
            self.empty(false, cx)
        };

        column()
            .size_full()
            .overflow_hidden()
            .bg(rgb(INK))
            .text_color(rgb(TEXT))
            .text_size(px(13.))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .when(client_title, |el| {
                el.child(
                    gpui_component::TitleBar::new()
                        .bg(rgb(INK))
                        .child(label(crate::APP_NAME, 13., MUTED))
                        .on_close_window(
                            cx.listener(|this, _, window, cx| this.close_dashboard(window, cx)),
                        ),
                )
            })
            .child(self.navigation(signed_in, width.into(), cx))
            .when(signed_in, |el| {
                el.child(self.session(live, fraction, layout, cx))
                    .child(self.health(cx))
            })
            .when(
                signed_in && self.inventory.error.is_some() && self.inventory.snapshot().is_some(),
                |el| {
                    el.child(
                        row()
                            .flex_none()
                            .px(px(GUTTER))
                            .py_2()
                            .gap_2()
                            .bg(rgb(WARNING_BG))
                            .child(icon(IconName::TriangleAlert, 16., GOLD))
                            .child(label(
                                "Refresh failed. Showing the previous inventory.",
                                13.,
                                GOLD,
                            )),
                    )
                },
            )
            .child(page)
            .children(gpui_component::Root::render_notification_layer(window, cx))
    }
}

#[cfg(test)]
mod palette_tests {
    use super::*;

    fn luminance(c: Rgba) -> f32 {
        let linear = |x: f32| {
            if x <= 0.04045 {
                x / 12.92
            } else {
                ((x + 0.055) / 1.055).powf(2.4)
            }
        };
        linear(c.r) * 0.2126 + linear(c.g) * 0.7152 + linear(c.b) * 0.0722
    }

    fn contrast(light: Rgba, dark: Rgba) -> f32 {
        (luminance(light) + 0.05) / (luminance(dark) + 0.05)
    }

    #[test]
    fn text_stands_out_on_each_surface() {
        let surfaces = [INK, PANEL, SESSION, SURFACE, LINE].map(rgb);
        for background in surfaces.into_iter().chain(selection_colors()) {
            for foreground in [TEXT, MUTED, ACCENT, GOLD, MINT, RED] {
                assert!(
                    contrast(rgb(foreground), background) >= 4.5,
                    "#{foreground:06x} on {background:?}"
                );
            }
        }
    }

    #[test]
    fn action_labels_and_progress_stand_out_across_the_gradients() {
        for (stops, dark, minimum) in [
            (ACTION, ACTION_INK, 4.5),
            (HIGHLIGHT, ACTION_INK, 4.5),
            (HIGHLIGHT, TRACK, 3.0),
        ] {
            let [start, end] = stops.map(rgb);
            for step in 0..=100 {
                let fill = start.blend(Rgba {
                    a: step as f32 / 100.,
                    ..end
                });
                assert!(
                    contrast(fill, rgb(dark)) >= minimum,
                    "{fill:?} vs #{dark:06x} at {step}%"
                );
            }
        }
    }
}
