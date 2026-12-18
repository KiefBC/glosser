use super::*;
use crate::priorities::Section;

fn tool(
    id: &'static str,
    title: impl Into<String>,
    symbol: IconName,
    selected: bool,
) -> gpui::Stateful<Div> {
    let title = title.into();
    row()
        .id(id)
        .flex_none()
        .size(px(38.))
        .justify_center()
        .rounded(px(11.))
        .cursor_pointer()
        .when(selected, |el| {
            el.bg(rgb(SELECTED))
                .border_1()
                .border_color(rgba(0x8cebff55))
        })
        .when(!selected, |el| el.hover(|el| el.bg(rgb(SURFACE))))
        .child(icon(symbol, 18., if selected { AQUA } else { MUTED }))
        .tooltip(move |window, cx| Tooltip::new(title.clone()).build(window, cx))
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

    pub(super) fn rail(&self, signed_in: bool, cx: &Context<Self>) -> Div {
        let rail = column()
            .flex_none()
            .items_center()
            .py(px(14.))
            .gap(px(7.))
            .w(px(gallery::RAIL_WIDTH))
            .bg(rgba(0x061321b8))
            .border_r_1()
            .border_color(rgba(0xacdeff24))
            .child(
                column()
                    .id("cove")
                    .items_center()
                    .w(px(46.))
                    .py_1()
                    .rounded(px(10.))
                    .mb_1()
                    .child(water::mark(32.))
                    .child(mono("COVE", 10., AQUA))
                    .when(signed_in || self.editor.is_some(), |el| {
                        let hint = if self.editor.is_some() {
                            "Home · Discard unsaved settings"
                        } else {
                            "Home · Campaigns"
                        };
                        el.cursor_pointer()
                            .hover(|el| el.bg(rgb(SURFACE)))
                            .tooltip(move |window, cx| Tooltip::new(hint).build(window, cx))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.navigate(Page::Campaigns, window, cx);
                            }))
                    }),
            )
            .when(signed_in && self.editor.is_none(), |el| {
                el.children(
                    [
                        (Page::Campaigns, "Campaigns", IconName::LayoutDashboard),
                        (Page::Channels, "Channels", IconName::GalleryVerticalEnd),
                        (Page::Activity, "Activity", IconName::SquareTerminal),
                    ]
                    .map(|(page, title, symbol)| {
                        let hint = if page == Page::Channels {
                            format!("Channels · {}", self.monitor.channels.len())
                        } else {
                            title.into()
                        };
                        tool(title, hint, symbol, self.monitor.page == page).on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.navigate(page, window, cx);
                            },
                        ))
                    }),
                )
            })
            .child(div().flex_1())
            .when(signed_in, |el| {
                let updated = self
                    .inventory
                    .snapshot
                    .as_ref()
                    .map_or("—", |s| s.updated_at.as_str());
                let label = if self.inventory.error.is_some() {
                    "Retry"
                } else {
                    "Refresh"
                };
                if self.inventory.loading {
                    el.child(
                        row()
                            .size(px(38.))
                            .justify_center()
                            .child(Spinner::new().small().color(rgb(AQUA).into())),
                    )
                } else {
                    el.child(
                        tool(
                            "refresh",
                            format!("{label} inventory · Last updated {updated}"),
                            IconName::Redo,
                            false,
                        )
                        .when(!matches!(self.miner, Miner::Stopping), |el| {
                            el.on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))
                        }),
                    )
                }
            });
        #[cfg(target_os = "macos")]
        let rail = rail.when(self.desktop.available() && self.panel.is_none(), |el| {
            let title = if self.closes_to_tray() {
                "Hide · Closing also hides the window. ⌘Q to quit"
            } else {
                "Hide dashboard"
            };
            el.child(
                tool("hide-dashboard", title, IconName::EyeOff, false)
                    .on_click(cx.listener(|_, _, _, cx| cx.hide())),
            )
        });
        rail.when(self.panel.is_none(), |el| {
            el.child(
                tool(
                    "settings",
                    "Settings",
                    IconName::Settings,
                    self.editor.is_some(),
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_settings(Section::General, window, cx)
                })),
            )
        })
        .when(
            signed_in && self.editor.is_none() && !self.inventory.loading,
            |el| {
                el.child(
                    tool("sign-out", "Sign out", IconName::CircleUser, false).on_click(
                        cx.listener(|this, _, window, cx| this.account_action(window, cx)),
                    ),
                )
            },
        )
    }
}
