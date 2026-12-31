use super::*;
use crate::{priorities::Section, updates::RELEASES_URL};
use gpui::{ease_in_out, Animation, AnimationExt};
use std::time::Duration;

fn tab_content(title: &'static str, symbol: IconName, selected: bool) -> impl IntoElement {
    let tint = if selected { TEXT } else { MUTED };
    let content = row()
        .h(px(32.))
        .px_3()
        .gap_2()
        .rounded(px(6.))
        .child(icon(symbol, 15., tint))
        .child(label(title, 13., tint).font_weight(FontWeight::SEMIBOLD));

    if selected {
        content
            .with_animation(
                "tab-selection",
                Animation::new(Duration::from_millis(140)).with_easing(ease_in_out),
                |tab, progress| tab.bg(selection().opacity(progress)),
            )
            .into_any_element()
    } else {
        content
            .group_hover(title, |tab| tab.bg(rgb(SESSION)))
            .into_any_element()
    }
}

fn tool(
    id: &'static str,
    title: &'static str,
    symbol: IconName,
    caption: Option<&'static str>,
) -> gpui::Stateful<Div> {
    row()
        .id(id)
        .flex_none()
        .px_2()
        .gap_1p5()
        .h(px(30.))
        .justify_center()
        .rounded(px(5.))
        .cursor_pointer()
        .hover(|el| el.bg(rgb(SURFACE)))
        .child(icon(symbol, 16., MUTED))
        .when_some(caption, |el, caption| el.child(label(caption, 13., TEXT)))
        .tooltip(move |window, cx| Tooltip::new(title).build(window, cx))
}

fn update_link(version: &semver::Version, compact: bool) -> impl IntoElement {
    let version = version.clone();
    let caption: SharedString = if compact {
        "Update".into()
    } else {
        format!("v{version} available").into()
    };
    row()
        .id("view-release")
        .flex_none()
        .max_w(px(160.))
        .h(px(28.))
        .px_2()
        .gap_1p5()
        .rounded(px(5.))
        .bg(selection())
        .cursor_pointer()
        .hover(|el| el.bg(rgb(SURFACE)))
        .child(
            label(caption, 12., ACCENT)
                .font_weight(FontWeight::SEMIBOLD)
                .min_w_0()
                .truncate(),
        )
        .child(icon(IconName::ExternalLink, 13., ACCENT))
        .tooltip(move |window, cx| {
            Tooltip::new(format!(
                "Glosser v{version} is available · View release on GitHub"
            ))
            .build(window, cx)
        })
        .on_click(|_, _, cx| cx.open_url(RELEASES_URL))
}

impl Glosser {
    fn navigate(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window);
        self.editor = None;
        self.monitor.page = page;
        if page == Page::Channels && !self.monitor.channels.is_empty() {
            self.channel_scroll
                .scroll_to_item(0, gpui::ScrollStrategy::Top);
        }
        if page == Page::History {
            self.reveal_history();
        }
        self.monitor_scroll.set_offset(Default::default());
        cx.notify();
    }

    pub(super) fn navigation(&self, signed_in: bool, width: f32, cx: &Context<Self>) -> Div {
        let show_tabs = signed_in && self.editor.is_none();
        let update = self.updates.available().filter(|_| self.panel.is_none());
        let captions = !show_tabs || width >= if update.is_some() { 960. } else { 920. };
        let bar = row()
            .flex_none()
            .h(px(HEADER_HEIGHT))
            .px(px(GUTTER))
            .gap_1()
            .bg(rgb(INK))
            .border_b_1()
            .border_color(rgb(LINE))
            .child(
                row()
                    .id("home")
                    .gap_2()
                    .flex_none()
                    .child(identity::mark(21.))
                    .child(display(crate::APP_NAME, 15.))
                    .child(label(concat!("v", env!("CARGO_PKG_VERSION")), 11., MUTED))
                    .when(signed_in || self.editor.is_some(), |el| {
                        let hint = if self.editor.is_some() {
                            "Home · Discard unsaved settings"
                        } else {
                            "Home · Campaigns"
                        };
                        el.cursor_pointer()
                            .tooltip(move |window, cx| Tooltip::new(hint).build(window, cx))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.navigate(Page::Campaigns, window, cx);
                            }))
                    }),
            )
            .child(div().w(px(GUTTER)))
            .when(show_tabs, |el| {
                el.children(
                    [
                        (Page::Campaigns, "Campaigns", IconName::LayoutDashboard),
                        (Page::Channels, "Channels", IconName::GalleryVerticalEnd),
                        (Page::Activity, "Activity", IconName::SquareTerminal),
                        (Page::History, "History", IconName::Calendar),
                    ]
                    .map(|(page, title, symbol)| {
                        row()
                            .id(title)
                            .group(title)
                            .flex_none()
                            .h_full()
                            .cursor_pointer()
                            .child(tab_content(title, symbol, self.monitor.page == page))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.navigate(page, window, cx);
                            }))
                    }),
                )
            })
            .child(div().flex_1())
            .when_some(update, |el, version| {
                el.child(update_link(version, show_tabs && width < 1000.))
            });
        let bar = bar.when(
            self.desktop.can_background() && self.panel.is_none(),
            |el| {
                let title = if !self.closes_to_background() {
                    crate::desktop::HIDE_LABEL
                } else if cfg!(target_os = "macos") {
                    "Hide · Closing also hides the window. ⌘Q to quit"
                } else if cfg!(windows) {
                    "Hide · Closing also hides the window. Ctrl+Q to quit"
                } else {
                    "Minimize · Closing also minimizes the window. Ctrl+Q to quit"
                };
                el.child(
                    tool("hide-dashboard", title, IconName::EyeOff, None).on_click(
                        cx.listener(|_, _, window, cx| crate::desktop::hide_dashboard(window, cx)),
                    ),
                )
            },
        );
        bar.when(self.panel.is_none(), |el| {
            el.child(
                tool(
                    "settings",
                    "Settings",
                    IconName::Settings,
                    captions.then_some("Settings"),
                )
                .when(self.editor.is_some(), |el| el.bg(selection()))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_settings(Section::General, window, cx)
                })),
            )
        })
        .when(show_tabs && !self.inventory.loading, |el| {
            el.child(
                tool(
                    "sign-out",
                    "Sign out",
                    IconName::CircleUser,
                    captions.then_some("Sign out"),
                )
                .on_click(cx.listener(|this, _, window, cx| this.account_action(window, cx))),
            )
        })
    }
}
