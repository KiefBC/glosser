use super::*;
use crate::priorities::Section;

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

impl Glosser {
    fn navigate(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window);
        self.editor = None;
        self.monitor.page = page;
        if page == Page::Channels && !self.monitor.channels.is_empty() {
            self.channel_scroll
                .scroll_to_item(0, gpui::ScrollStrategy::Top);
        }
        self.monitor_scroll.set_offset(Default::default());
        cx.notify();
    }

    pub(super) fn navigation(&self, signed_in: bool, cx: &Context<Self>) -> Div {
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
                    .child(display("Twitch Glosser", 15.))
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
            .child(div().w(px(20.)).flex_none())
            .when(signed_in && self.editor.is_none(), |el| {
                el.children(
                    [
                        (Page::Campaigns, "Campaigns", IconName::LayoutDashboard),
                        (Page::Channels, "Channels", IconName::GalleryVerticalEnd),
                        (Page::Activity, "Activity", IconName::SquareTerminal),
                    ]
                    .map(|(page, title, symbol)| {
                        let selected = self.monitor.page == page;
                        let tint = if selected { TEXT } else { MUTED };
                        row()
                            .id(title)
                            .relative()
                            .flex_none()
                            .h_full()
                            .px_3()
                            .gap_2()
                            .cursor_pointer()
                            .hover(|el| el.bg(rgb(PANEL)))
                            .child(icon(symbol, 15., if selected { ACCENT } else { MUTED }))
                            .child(label(title, 13., tint).font_weight(FontWeight::SEMIBOLD))
                            .when(selected, |el| {
                                el.child(
                                    div()
                                        .absolute()
                                        .bottom_0()
                                        .left_0()
                                        .w_full()
                                        .h(px(2.))
                                        .bg(rgb(ACCENT)),
                                )
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.navigate(page, window, cx);
                            }))
                    }),
                )
            })
            .child(div().flex_1());
        #[cfg(target_os = "macos")]
        let bar = bar.when(self.desktop.available() && self.panel.is_none(), |el| {
            let title = if self.closes_to_tray() {
                "Hide · Closing also hides the window. ⌘Q to quit"
            } else {
                "Hide dashboard"
            };
            el.child(
                tool("hide-dashboard", title, IconName::EyeOff, None)
                    .on_click(cx.listener(|_, _, _, cx| cx.hide())),
            )
        });
        bar.when(self.panel.is_none(), |el| {
            el.child(
                tool("settings", "Settings", IconName::Settings, Some("Settings"))
                    .when(self.editor.is_some(), |el| el.bg(rgb(SELECTED)))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_settings(Section::General, window, cx)
                    })),
            )
        })
        .when(
            signed_in && self.editor.is_none() && !self.inventory.loading,
            |el| {
                el.child(
                    tool(
                        "sign-out",
                        "Sign out",
                        IconName::CircleUser,
                        Some("Sign out"),
                    )
                    .on_click(cx.listener(|this, _, window, cx| this.account_action(window, cx))),
                )
            },
        )
    }
}
