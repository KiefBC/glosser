use super::*;
use crate::account::{Panel, Source};

fn button(
    title: &'static str,
    primary: bool,
    cx: &Context<Glosser>,
    click: fn(&mut Glosser, &mut Window, &mut Context<Glosser>),
) -> impl IntoElement {
    label(title, 13., if primary { INK } else { TEXT })
        .id(title)
        .font_weight(FontWeight::SEMIBOLD)
        .rounded_md()
        .px_4()
        .py_2()
        .cursor_pointer()
        .bg(rgb(if primary { AQUA } else { SURFACE }))
        .hover(move |el| el.bg(rgb(if primary { HOVER } else { LINE })))
        .on_click(cx.listener(move |this, _, window, cx| click(this, window, cx)))
}

impl Glosser {
    pub(super) fn account_view(&self, cx: &Context<Self>) -> Div {
        let cancel = || {
            button("Cancel", false, cx, |this, window, cx| {
                this.panel = None;
                this.focus.focus(window);
                cx.notify();
            })
        };
        let content = column()
            .gap_3()
            .flex_1()
            .min_w_0()
            .justify_center()
            .p(px(26.));
        let card = match &self.panel {
            None => content
                .child(mono("TWITCH DROPS", 12., VIOLET))
                .child(display("Sign in to Twitch", 28.))
                .child(label("Sign in with your default browser, then paste the return URL here to connect your account.", 14., MUTED))
                .child(row().mt_2().child(button("Sign in with Twitch", true, cx, Self::account_action))),
            Some(Panel::Login { input, error, .. }) => content
                .child(display("Finish signing in", 24.))
                .child(label("After signing in, copy the entire URL from your browser’s address bar when Twitch returns you to its home page. Paste it below within five minutes.", 14., TEXT))
                .child(label("The URL contains your access token. Paste it only here and clear your clipboard afterward.", 13., GOLD))
                .child(Input::new(input).bg(rgb(INK)))
                .when_some(*error, |el,msg| el.child(label(msg, 13., GOLD)))
                .child(row().gap_2()
                    .child(button("Open Twitch again", false, cx, Self::manual_login))
                    .child(div().flex_1())
                    .child(cancel())
                    .child(button("Continue", true, cx, |this,_,cx| this.submit_login(cx)))),
            Some(Panel::Failed(error)) => content
                .child(display("Sign-in failed", 24.))
                .child(label(*error, 14., GOLD))
                .child(row().justify_end().gap_2().child(cancel())
                    .child(button("Retry in default browser", true, cx, Self::account_action))),
            Some(Panel::Confirm(error)) => content
                .child(display("Sign out of Twitch Glosser?", 24.))
                .child(label(if self.source == Source::Environment {
                    "This disconnects the app until you sign in again or restart. Your environment token stays unchanged."
                } else {
                    "This removes the local Twitch session shared with the CLI. You’ll stay signed in to Twitch in your browser."
                }, 14., MUTED))
                .when_some(*error, |el,msg| el.child(label(msg, 13., GOLD)))
                .child(row().justify_end().gap_2().child(cancel())
                    .child(button(if self.worker.is_some() { "Stop mining & sign out" } else { "Sign out" }, true, cx, Self::sign_out))),
            Some(Panel::Verifying | Panel::SigningOut) => content.child(row().gap_2()
                .child(Spinner::new().small().color(rgb(AQUA).into()))
                .child(label(if matches!(self.panel, Some(Panel::SigningOut)) { "Stopping mining and signing out…" } else { "Verifying your Twitch session…" }, 14., TEXT))),
        };
        column()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .child(
                glass(div().flex())
                    .flex_none()
                    .w(px(710.))
                    .min_h(px(248.))
                    .overflow_hidden()
                    .child(
                        div()
                            .relative()
                            .w(px(184.))
                            .flex_none()
                            .overflow_hidden()
                            .child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .size_full()
                                    .child(water::landscape("Cove")),
                            ),
                    )
                    .child(card),
            )
    }
}
