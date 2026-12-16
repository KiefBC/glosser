use super::*;
use crate::priorities::{self, Editor};
use twitch_miner::{constants::PriorityMode, settings::Settings};

fn action(
    id: String,
    text: &'static str,
    selected: bool,
    cx: &Context<Glosser>,
    edit: impl Fn(&mut Settings) + 'static,
) -> impl IntoElement {
    label(text, 13., if selected { INK } else { IRIS })
        .id(SharedString::from(id))
        .flex_none()
        .rounded_md()
        .px_3()
        .py_1()
        .bg(rgb(if selected { IRIS } else { SURFACE }))
        .cursor_pointer()
        .hover(move |el| el.bg(rgb(if selected { 0xd1bcff } else { LINE })))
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
        line = line.child(label(format!("{}", index + 1), 13., IRIS).w(px(25.)));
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

impl Glosser {
    pub(super) fn priority_editor(&self, editor: &Editor, cx: &Context<Self>) -> Div {
        let draft = &editor.draft;
        let mode = draft.priority_mode();
        let explanation = match mode {
            PriorityMode::EndingSoonest => {
                "Watch ranked games first, then other linked games in order of campaign end time."
            }
            PriorityMode::PriorityOnly => {
                "Only watch ranked games. The first game with an eligible stream wins."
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
        let validation = priorities::validate(draft, &self.inventory);
        let error = editor.error.or_else(|| validation.err());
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
                    .child(
                        label("Game priorities", 19., TEXT)
                            .font_weight(FontWeight::BOLD)
                            .flex_1(),
                    )
                    .children(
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
            .child(label(explanation, 13., MUTED).flex_none())
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        column()
                            .id("linked-priorities")
                            .size_full()
                            .pr_3()
                            .track_scroll(&self.priority_scroll)
                            .overflow_y_scroll()
                            .child(
                                label(format!("Ranked games  ·  {count}"), 14., TEXT)
                                    .flex_none()
                                    .mt_3()
                                    .font_weight(FontWeight::SEMIBOLD),
                            )
                            .when(ranked.is_empty(), |el| {
                                el.child(
                                    label("Add a game below to give it priority.", 13., MUTED)
                                        .flex_none()
                                        .mt_2(),
                                )
                            })
                            .children(
                                ranked
                                    .iter()
                                    .enumerate()
                                    .map(|(i, g)| game_row(g, Some(i), ranked, cx)),
                            )
                            .child(
                                label(
                                    format!("Other linked games  ·  {}", others.len()),
                                    14.,
                                    TEXT,
                                )
                                .flex_none()
                                .mt_4()
                                .font_weight(FontWeight::SEMIBOLD),
                            )
                            .children(others.iter().map(|g| game_row(g, None, ranked, cx))),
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
                            error.unwrap_or("Active and upcoming games with linked accounts"),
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
                        label(
                            "Save & apply",
                            13.,
                            if validation.is_err() { MUTED } else { INK },
                        )
                        .id("save-priorities")
                        .rounded_md()
                        .px_4()
                        .py_2()
                        .font_weight(FontWeight::SEMIBOLD)
                        .bg(rgb(if validation.is_err() { SURFACE } else { IRIS }))
                        .when(validation.is_ok(), |el| {
                            el.cursor_pointer()
                                .hover(|el| el.bg(rgb(0xd1bcff)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let Some(mut editor) = this.editor.take() else {
                                        return;
                                    };
                                    match this.miner.save_priorities(&mut editor.draft) {
                                        Ok(()) => this.settings = editor.draft,
                                        Err(message) => {
                                            editor.error = Some(message);
                                            this.editor = Some(editor);
                                        }
                                    }
                                    cx.notify();
                                }))
                        }),
                    ),
            )
    }
}
