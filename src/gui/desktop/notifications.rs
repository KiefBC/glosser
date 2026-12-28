pub(super) struct Alert {
    pub(super) title: &'static str,
    pub(super) subtitle: String,
    pub(super) body: String,
}

#[cfg(target_os = "macos")]
const DISPLAY: &str = r#"on run argv
    display notification (item 3 of argv) with title (item 1 of argv) subtitle (item 2 of argv)
end run"#;

#[cfg(target_os = "macos")]
impl Alert {
    fn command(&self) -> std::process::Command {
        let mut command = std::process::Command::new("/usr/bin/osascript");
        command.args(["-e", DISPLAY, "--", self.title, &self.subtitle, &self.body]);
        command
    }

    pub(super) fn show(self) -> bool {
        self.command()
            .output()
            .is_ok_and(|output| output.status.success())
    }
}

#[cfg(target_os = "linux")]
impl Alert {
    fn message(&self) -> String {
        // Notification servers may interpret the body as markup, including links.
        format!("{}\n{}", self.subtitle, self.body)
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    }

    pub(super) fn show(self) -> bool {
        notify_rust::Notification::new()
            .appname(crate::APP_NAME)
            .icon(crate::APP_ID)
            .hint(notify_rust::Hint::DesktopEntry(crate::APP_ID.into()))
            .summary(self.title)
            .body(&self.message())
            .show()
            .is_ok()
    }
}

#[cfg(windows)]
impl Alert {
    pub(super) fn show(self) -> bool {
        use std::sync::LazyLock;
        use winrt_toast_reborn::{register, Toast, ToastManager};

        // A portable executable has no installer to register its notification identity.
        static REGISTERED: LazyLock<bool> =
            LazyLock::new(|| register(crate::APP_ID, crate::APP_NAME, None).is_ok());
        if !*REGISTERED {
            return false;
        }
        let mut toast = Toast::new();
        toast
            .text1(self.title)
            .text2(self.subtitle)
            .text3(self.body);
        ToastManager::new(crate::APP_ID).show(&toast).is_ok()
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn twitch_text_is_passed_as_data_even_when_it_looks_like_code() {
    let hostile = "-e display dialog \"test\"";
    let command = Alert {
        title: crate::APP_NAME,
        subtitle: hostile.into(),
        body: "quoted & 'reward'".into(),
    }
    .command();
    let args: Vec<_> = command.get_args().map(|a| a.to_str().unwrap()).collect();
    assert_eq!(
        args,
        ["-e", DISPLAY, "--", "Glosser", hostile, "quoted & 'reward'"]
    );
    assert!(!DISPLAY.contains(hostile));
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn twitch_text_is_never_interpreted_as_notification_markup() {
    let alert = Alert {
        title: crate::APP_NAME,
        subtitle: "Game & more".into(),
        body: "<a href='test'>Reward</a>".into(),
    };
    assert_eq!(
        alert.message(),
        "Game &amp; more\n&lt;a href='test'&gt;Reward&lt;/a&gt;"
    );
}
