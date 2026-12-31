use super::*;
use crate::priorities::{self, Editor, Section};
use crate::updates::Check;
use twitch_miner::{constants::PriorityMode, settings::Settings};

fn action(
    id: String,
    text: &'static str,
    selected: bool,
    cx: &Context<Glosser>,
    edit: impl Fn(&mut Settings) + 'static,
) -> impl IntoElement {
    label(text, 13., if selected { ACTION_INK } else { ACCENT })
        .id(SharedString::from(id))
        .font_weight(FontWeight::SEMIBOLD)
        .flex_none()
        .rounded_md()
        .px_3()
        .py_1()
        .cursor_pointer()
        .when_else(selected, primary_fill, secondary_fill)
        .on_click(cx.listener(move |this, _, _, cx| {
            if let Some(editor) = &mut this.editor {
                edit(&mut editor.draft);
                editor.error = None;
                cx.notify();
            }
        }))
}

fn game_row(game: &str, rank: Option<usize>, ranked: &[&str], cx: &Context<Glosser>) -> Div {
    let name = game.to_owned();
    let mut line = row()
        .flex_none()
        .h(px(46.))
        .gap_2()
        .border_b_1()
        .border_color(rgb(LINE));
    if let Some(index) = rank {
        line = line.child(mono(format!("{:02}", index + 1), 13., ACCENT).w(px(30.)));
    }
    line = line.child(label(name.clone(), 14., TEXT).flex_1().truncate());
    if let Some(index) = rank {
        for (caption, neighbor) in [("Up", index.checked_sub(1)), ("Down", Some(index + 1))] {
            if let Some(next) = neighbor.and_then(|i| ranked.get(i)) {
                let other = next.to_string();
                let game = name.clone();
                line = line.child(action(
                    format!("{caption}-{game}"),
                    caption,
                    false,
                    cx,
                    move |settings| priorities::swap(settings, &game, &other),
                ));
            }
        }
        line.child(action(
            format!("remove-{game}"),
            "Remove",
            false,
            cx,
            move |settings| settings.remove_from_priority(&name),
        ))
    } else {
        line.child(action(
            format!("add-{game}"),
            "+ Add",
            false,
            cx,
            move |settings| settings.add_to_priority(name.clone()),
        ))
    }
}

fn heading(title: impl Into<SharedString>) -> Div {
    row().flex_none().mt_2().child(display(title, 16.))
}

fn secondary_button(id: &'static str, title: &'static str, enabled: bool) -> gpui::Stateful<Div> {
    row()
        .id(id)
        .flex_none()
        .h(px(34.))
        .px_4()
        .rounded_md()
        .border_1()
        .border_color(rgb(TRACK))
        .bg(rgb(SURFACE))
        .when(enabled, |el| {
            el.cursor_pointer().hover(|el| el.bg(rgb(LINE)))
        })
        .child(
            label(title, 13., if enabled { TEXT } else { MUTED }).font_weight(FontWeight::SEMIBOLD),
        )
}

fn toggle(
    title: &'static str,
    hint: &'static str,
    enabled: bool,
    cx: &Context<Glosser>,
    set: fn(&mut Settings, bool),
) -> Div {
    row()
        .gap_3()
        .py_2()
        .flex_none()
        .border_b_1()
        .border_color(rgb(LINE))
        .child(
            column()
                .flex_1()
                .child(label(title, 14., TEXT).font_weight(FontWeight::SEMIBOLD))
                .child(label(hint, 12., MUTED)),
        )
        .child(action(
            title.into(),
            if enabled { "On" } else { "Off" },
            enabled,
            cx,
            move |s| set(s, !enabled),
        ))
}

impl Glosser {
    fn image_cache(&self, cx: &Context<Self>) -> Div {
        let busy = self.artwork.clearing();
        row()
            .flex_none()
            .gap_3()
            .py_2()
            .child(
                column()
                    .flex_1()
                    .min_w_0()
                    .child(label("Campaign artwork", 14., TEXT).font_weight(FontWeight::SEMIBOLD))
                    .child(label(
                        "Clears downloaded covers and drop images immediately. They reload as needed.",
                        12.,
                        MUTED,
                    ))
                    .when_some(self.artwork.clear_message(), |el, message| {
                        el.child(label(message, 12., TEXT).mt_1())
                    }),
            )
            .child(
                secondary_button("clear-image-cache", if busy { "Clearing…" } else { "Clear image cache" }, !busy)
                    .when(!busy, |el| el.on_click(cx.listener(|this, _, _, cx| {
                        this.artwork.clear();
                        cx.notify();
                    }))),
            )
    }

    fn general(&self, settings: &Settings, cx: &Context<Self>) -> Div {
        let quality = settings.connection_quality().clamp(1, 6);
        let checking = self.updates.checking();
        let general = column()
            .gap_2()
            .flex_none()
            .child(heading("Mining"))
            .child(toggle(
                "Auto-claim drops",
                "When off, claim rewards in your Twitch inventory to unlock the next drop.",
                settings.auto_claim(),
                cx,
                Settings::set_auto_claim,
            ))
            .child(toggle(
                "Badge and emote drops",
                "Include these rewards for linked games.",
                settings.enable_badges_emotes(),
                cx,
                Settings::set_enable_badges_emotes,
            ))
            .child(toggle(
                "Check stream eligibility",
                "Check each channel for available drops. Finding a stream may take longer.",
                settings.available_drops_check(),
                cx,
                Settings::set_available_drops_check,
            ))
            .child(heading("Storage"))
            .child(self.image_cache(cx));
        let general = general
            .child(heading("Background and notifications"))
            .when(self.desktop.can_background(), |el| {
                el.child(toggle(
                    "Keep mining when the window closes",
                    crate::desktop::BACKGROUND_HELP,
                    settings.background_mining(),
                    cx,
                    Settings::set_background_mining,
                ))
            })
            .when(!self.desktop.can_background(), |el| {
                el.child(label(
                    "Tray unavailable. Closing the window will quit.",
                    13.,
                    GOLD,
                ))
            })
            .child(toggle(
                "Desktop notifications",
                "Notify me about claimed drops and updates found while Glosser is in the background.",
                settings.tray_notifications(),
                cx,
                Settings::set_tray_notifications,
            ))
            .child(
                row()
                    .gap_3()
                    .child(
                        label("Send test notification", 13., ACCENT)
                            .id("test-notification")
                            .flex_none()
                            .cursor_pointer()
                            .rounded_md()
                            .px_3()
                            .py_1()
                            .map(secondary_fill)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.desktop.test_alert();
                                cx.notify();
                            })),
                    )
                    .child(label(
                        self.desktop.alert_status.message(),
                        12.,
                        if matches!(
                            self.desktop.alert_status,
                            crate::desktop::AlertStatus::Failed
                        ) {
                            GOLD
                        } else {
                            MUTED
                        },
                    )),
            )
            .child(heading("Updates"))
            .child(toggle(
                "Automatically check for updates",
                "Check GitHub at startup and daily while Glosser is open. You choose when to install.",
                settings.check_for_updates(),
                cx,
                Settings::set_check_for_updates,
            ))
            .child(
                row()
                    .gap_3()
                    .child(label(self.updates.message(), 13., MUTED).flex_1())
                    .child(
                        secondary_button("check-for-updates", "Check now", !checking)
                            .when(!checking, |el| {
                                el.on_click(cx.listener(|this, _, _, cx| {
                                    this.check_for_updates(Check::Manual, cx)
                                }))
                            }),
                    ),
            );
        general
            .child(heading("Network"))
            .child(row().gap_2().child(label(format!("HTTP timeout  ·  {} seconds",quality*10), 14.,TEXT).flex_1())
                .children((1..=6).map(|level| action(format!("quality-{level}"),["10s","20s","30s","40s","50s","60s"][level as usize - 1],level==quality,cx, move |s|s.set_connection_quality(level)))))
            .child(label("HTTP proxy  ·  Optional",14.,TEXT))
            .child(Input::new(&self.proxy).mask_toggle().bg(rgb(INK)))
            .child(label("Use http://host:port or https://host:port. Proxy credentials are saved in local settings as plain text. WebSockets connect directly.",12.,MUTED))
    }

    fn exclusions(&self, draft: &Settings, cx: &Context<Self>) -> Div {
        let mut excluded: Vec<_> = draft.exclude().iter().cloned().collect();
        excluded.sort();
        let mut games = priorities::games(draft, &self.inventory);
        games.sort_unstable();
        column().gap_2().flex_none()
            .child(label("Excluded games stay out of the inventory and mining queue. Restoring a game keeps its priority.",13.,MUTED))
            .child(row().gap_2().child(div().flex_1().child(Input::new(&self.exclusion).cleanable(true).bg(rgb(INK))))
                .child(label("Exclude game",13.,ACCENT).id("exclude-by-name").rounded_md().px_3().py_1().cursor_pointer().map(secondary_fill)
                    .on_click(cx.listener(|this,_,window,cx| {
                        let name = this.exclusion.read(cx).value().trim().to_owned();
                        if let Some(editor) = &mut this.editor {
                            if !name.is_empty() {
                                editor.draft.add_to_exclude(name);
                                this.exclusion.update(cx,|input,cx|input.set_value("",window,cx));
                                cx.notify();
                            }
                        }
                    }))))
            .child(heading(format!("Excluded  ·  {}",excluded.len())))
            .children(excluded.into_iter().map(|game|row().flex_none().gap_2()
                .child(label(game.clone(),14.,TEXT).flex_1().truncate())
                .child(action(format!("restore-{game}"),"Restore",false,cx,move |s|s.remove_from_exclude(&game)))))
            .child(heading(format!("Linked games  ·  {}",games.len())))
            .children(games.into_iter().map(|g|{
                let game = g.to_owned();
                row().flex_none().gap_2()
                    .child(label(game.clone(),14.,TEXT).flex_1().truncate())
                    .child(action(format!("exclude-{game}"),"Exclude",false,cx,move |s|s.add_to_exclude(game.clone())))
            }))
    }

    fn priority_editor(&self, draft: &Settings, cx: &Context<Self>) -> Div {
        let mode = draft.priority_mode();
        let explanation = match mode {
            PriorityMode::EndingSoonest => {
                "Watch ranked games first, then other linked games in order of campaign end time."
            }
            PriorityMode::PriorityOnly => {
                "Only watch ranked games, starting with the first available stream."
            }
            PriorityMode::LowAvblFirst => {
                "Watch ranked games first, then linked games with the least time to spare."
            }
        };
        let games = priorities::games(draft, &self.inventory);
        let count = games
            .iter()
            .take_while(|g| draft.priority().iter().any(|p| p == **g))
            .count();
        let (ranked, others) = games.split_at(count);
        column()
            .flex_none()
            .gap_2()
            .child(row().gap_2().children(priorities::MODES.map(|m| {
                let label = priorities::mode_label(m);
                action(label.into(), label, m == mode, cx, move |settings| {
                    settings.set_priority_mode(m)
                })
            })))
            .child(label(explanation, 13., MUTED))
            .child(heading(format!("Ranked games  ·  {count}")))
            .when(ranked.is_empty(), |el| {
                el.child(label("Add a game below to give it priority.", 13., MUTED))
            })
            .children(
                ranked
                    .iter()
                    .enumerate()
                    .map(|(i, g)| game_row(g, Some(i), ranked, cx)),
            )
            .child(heading(format!("Other linked games  ·  {}", others.len())))
            .children(others.iter().map(|g| game_row(g, None, ranked, cx)))
    }

    pub(super) fn settings_editor(&self, editor: &Editor, cx: &Context<Self>) -> Div {
        let draft = &editor.draft;
        let priority_error = priorities::validate(draft, &self.inventory).err();
        let can_save =
            priority_error.is_none() || !self.miner.requires_rank_validation(&self.settings, draft);
        let error = editor.error.or(priority_error);
        let sidebar = column()
            .flex_none()
            .w(px(168.))
            .gap_1()
            .px_3()
            .py_4()
            .bg(rgb(PANEL))
            .border_r_1()
            .border_color(rgb(LINE))
            .child(display("Settings", 19.).px_2().pb_2())
            .children(
                [
                    (Section::General, "General"),
                    (Section::Priorities, "Priorities"),
                    (Section::Exclusions, "Exclusions"),
                ]
                .map(|(section, title)| {
                    let selected = editor.section == section;
                    label(title, 13., if selected { ACCENT } else { MUTED })
                        .font_weight(FontWeight::SEMIBOLD)
                        .id(title)
                        .rounded(px(5.))
                        .px_2()
                        .py_2()
                        .when(selected, |el| el.bg(selection()))
                        .cursor_pointer()
                        .when(!selected, |el| el.hover(|el| el.bg(rgb(SURFACE))))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_settings(section, window, cx)
                        }))
                }),
            );
        let cancel = secondary_button("cancel-edit", "Cancel", true).on_click(cx.listener(
            |this, _, window, cx| {
                this.editor = None;
                this.focus.focus(window);
                cx.notify();
            },
        ));
        let form = column()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        column()
                            .id("settings-list")
                            .size_full()
                            .px(px(GUTTER))
                            .py_4()
                            .track_scroll(&self.priority_scroll)
                            .overflow_y_scroll()
                            .child(match editor.section {
                                Section::General => self.general(draft, cx),
                                Section::Priorities => self.priority_editor(draft, cx),
                                Section::Exclusions => self.exclusions(draft, cx),
                            }),
                    )
                    .vertical_scrollbar(&self.priority_scroll),
            )
            .child(
                row()
                    .flex_none()
                    .gap_3()
                    .px(px(GUTTER))
                    .py_2()
                    .border_t_1()
                    .border_color(rgb(LINE))
                    .child(
                        label(
                            error.unwrap_or("Changes apply to this session and future runs."),
                            12.,
                            if error.is_some() { GOLD } else { MUTED },
                        )
                        .flex_1(),
                    )
                    .child(cancel)
                    .child(
                        label(
                            "Save & apply",
                            13.,
                            if can_save { ACTION_INK } else { MUTED },
                        )
                        .id("save-settings")
                        .flex_none()
                        .rounded_md()
                        .px_4()
                        .py_2()
                        .font_weight(FontWeight::SEMIBOLD)
                        .when(!can_save, |el| el.bg(rgb(SURFACE)))
                        .when(can_save, |el| {
                            primary_fill(el)
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| this.save_settings(cx)))
                        }),
                    ),
            );
        div().flex().flex_1().min_h_0().child(sidebar).child(form)
    }
}
