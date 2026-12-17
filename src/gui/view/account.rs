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
        .bg(rgb(if primary { IRIS } else { SURFACE }))
        .hover(move |el| el.bg(rgb(if primary { 0xd1bcff } else { LINE })))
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
        let title = |name: &'static str| label(name, 22., TEXT).font_weight(FontWeight::BOLD);
        let content = column()
            .gap_3()
            .w(px(536.))
            .p_5()
            .rounded_lg()
            .bg(rgb(RAIL))
            .border_1()
            .border_color(rgb(LINE));
        let card=match &self.panel {
            None => content
                .child(title("Sign in to Twitch"))
                .child(label("Connect your account to see linked campaigns, choose games and track rewards.",14.,MUTED))
                .child(row().child(button("Sign in with Twitch",true,cx,Self::account_action))),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            Some(Panel::Browser { .. }) => content
                .child(title("Finish signing in on Twitch"))
                .child(label("Sign in to Twitch in the separate window and complete any security checks. The window will close automatically. No need to copy the URL.",14.,TEXT))
                .child(row().gap_2()
                    .child(Spinner::new().small().color(rgb(IRIS).into()))
                    .child(label("Waiting for Twitch · 5-minute limit",13.,MUTED)))
                .child(row().gap_2()
                    .child(button("Use default browser",false,cx,Self::manual_login))
                    .child(div().flex_1()).child(cancel())),
            Some(Panel::Login {input,error,..}) => content
                .child(title("Finish signing in"))
                .child(label("Sign in on Twitch in your browser. Copy the entire URL from the address bar after Twitch returns you to its home page.",14.,TEXT))
                .child(label("The URL contains your access token. Paste it only here and clear your clipboard afterward.",13.,GOLD))
                .child(Input::new(input).bg(rgb(INK)))
                .when_some(*error,|el,msg|el.child(label(msg,13.,GOLD)))
                .child(row().gap_2().child(button("Open Twitch again",false,cx,Self::manual_login))
                    .child(div().flex_1()).child(cancel()).child(button("Continue",true,cx,|this,_,cx|this.submit_login(cx)))),
            Some(Panel::Failed(error))=>content.child(title("Sign-in failed"))
                .child(label(*error,14.,GOLD))
                .child(row().gap_2()
                    .when(cfg!(any(target_os="macos",target_os="linux")),|el|el.child(button("Use default browser",false,cx,Self::manual_login)))
                    .child(div().flex_1()).child(cancel()).child(button("Try again",true,cx,Self::account_action))),
            Some(Panel::Confirm(error))=>content.child(title("Sign out of Twitch Glosser?"))
                .child(label(if self.source==Source::Environment {
                    "This disconnects the app until you sign in again or restart. Your environment token stays unchanged."
                } else {
                    "This removes the local Twitch session shared with the CLI. You’ll stay signed in to Twitch in your browser."
                },14.,MUTED))
                .when_some(*error,|el,msg|el.child(label(msg,13.,GOLD)))
                .child(row().justify_end().gap_2().child(cancel()).child(button(if self.worker.is_some(){"Stop mining & sign out"}else{"Sign out"},true,cx,Self::sign_out))),
            Some(Panel::Verifying | Panel::SigningOut) => content.child(row().gap_2()
                .child(Spinner::new().small().color(rgb(IRIS).into()))
                .child(label(if matches!(self.panel,Some(Panel::SigningOut)){"Stopping mining and signing out…"}else{"Verifying your Twitch session…"},14.,TEXT))),
        };
        column()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .child(card)
    }
}
