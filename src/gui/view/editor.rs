use super::*;
use crate::priorities::{self, Editor, Section};
use twitch_miner::{constants::PriorityMode, settings::Settings};

fn action(
    id: String,
    text: &'static str,
    selected: bool,
    cx: &Context<Glosser>,
    edit: impl Fn(&mut Settings) + 'static,
) -> impl IntoElement {
    label(text, 13., if selected { INK } else { AQUA })
        .id(SharedString::from(id))
        .font_weight(FontWeight::SEMIBOLD)
        .flex_none()
        .rounded_md()
        .px_3()
        .py_1()
        .bg(rgb(if selected { AQUA } else { SURFACE }))
        .cursor_pointer()
        .hover(move |el| el.bg(rgb(if selected { HOVER } else { LINE })))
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
        line = line.child(mono(format!("{:02}", index + 1), 13., VIOLET).w(px(30.)));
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
    row()
        .flex_none()
        .gap_2()
        .mt_2()
        .child(div().w(px(4.)).h(px(16.)).rounded_full().bg(rgb(VIOLET)))
        .child(display(title, 17.))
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
    fn general(&self, settings: &Settings, cx: &Context<Self>) -> Div {
        let quality = settings.connection_quality().clamp(1, 6);
        let general = column().gap_2().flex_none();
        #[cfg(target_os = "macos")]
        let general = general
            .child(heading("Menu bar and notifications"))
            .when(self.desktop.available(), |el| {
                el.child(toggle(
                    "Keep mining when the window closes",
                    "Reopen Twitch Glosser from the menu bar. Quit always stops mining.",
                    settings.background_mining(),
                    cx,
                    Settings::set_background_mining,
                ))
            })
            .when(!self.desktop.available(), |el| {
                el.child(label(
                    "Menu bar unavailable. Closing the window will quit.",
                    13.,
                    GOLD,
                ))
            })
            .child(toggle(
                "Drop notifications",
                "Notify me when Twitch confirms a reward claim.",
                settings.tray_notifications(),
                cx,
                Settings::set_tray_notifications,
            ))
            .child(
                row()
                    .gap_3()
                    .child(
                        label("Send test notification", 13., AQUA)
                            .id("test-notification")
                            .flex_none()
                            .cursor_pointer()
                            .rounded_md()
                            .px_3()
                            .py_1()
                            .bg(rgb(SURFACE))
                            .hover(|el| el.bg(rgb(LINE)))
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
            );
        general
            .child(heading("Mining"))
            .child(toggle("Badge and emote drops","Include these rewards for linked games.", settings.enable_badges_emotes(),cx, Settings::set_enable_badges_emotes))
            .child(toggle("Check stream eligibility","Check each channel for available drops. Finding a stream may take longer.",settings.available_drops_check(),cx,Settings::set_available_drops_check))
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
                .child(label("Exclude game",13.,AQUA).id("exclude-by-name").rounded_md().px_3().py_1().cursor_pointer().bg(rgb(SURFACE)).hover(|el|el.bg(rgb(LINE)))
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
            .child(
                row().gap_2().children(
                    [
                        PriorityMode::EndingSoonest,
                        PriorityMode::PriorityOnly,
                        PriorityMode::LowAvblFirst,
                    ]
                    .map(|m| {
                        let label = priorities::mode_label(m);
                        action(label.into(), label, m == mode, cx, move |settings| {
                            settings.set_priority_mode(m)
                        })
                    }),
                ),
            )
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
        let error = editor
            .error
            .or_else(|| priorities::validate(draft, &self.inventory).err());
        column()
            .flex_1()
            .min_h_0()
            .px_5()
            .py_3()
            .gap_2()
            .child(
                row()
                    .flex_none()
                    .gap_2()
                    .child(display("Settings", 26.).flex_1())
                    .children(
                        [
                            (Section::General, "General"),
                            (Section::Priorities, "Priorities"),
                            (Section::Exclusions, "Exclusions"),
                        ]
                        .map(|(section, title)| {
                            let selected = editor.section == section;
                            label(title, 13., if selected { AQUA } else { MUTED })
                                .font_weight(FontWeight::SEMIBOLD)
                                .id(title)
                                .rounded_md()
                                .px_3()
                                .py_1()
                                .when(selected, |el| el.bg(rgb(SELECTED)))
                                .cursor_pointer()
                                .when(!selected, |el| el.hover(|el| el.bg(rgb(SURFACE))))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_settings(section, window, cx)
                                }))
                        }),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        glass(column())
                            .id("settings-list")
                            .size_full()
                            .px_4()
                            .pt_2()
                            .pb_4()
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
                    .pt_2()
                    .border_t_1()
                    .border_color(rgb(LINE))
                    .child(
                        label(
                            error.unwrap_or("Changes apply to this session and future runs."),
                            13.,
                            if error.is_some() { GOLD } else { MUTED },
                        )
                        .flex_1()
                        .truncate(),
                    )
                    .child(
                        label("Cancel", 13., MUTED)
                            .id("cancel-edit")
                            .cursor_pointer()
                            .px_3()
                            .py_2()
                            .hover(|el| el.text_color(rgb(TEXT)))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.editor = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        label("Save & apply", 13., INK)
                            .id("save-settings")
                            .rounded_md()
                            .px_4()
                            .py_2()
                            .font_weight(FontWeight::SEMIBOLD)
                            .bg(rgb(AQUA))
                            .cursor_pointer()
                            .hover(|el| el.bg(rgb(HOVER)))
                            .on_click(cx.listener(|this, _, _, cx| this.save_settings(cx))),
                    ),
            )
    }
}
