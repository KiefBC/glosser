use crate::{
    mining::{Miner, NowMining},
    priorities, Glosser, Source,
};
use gpui::{App, AppContext, Context, Image, ImageFormat, Window};
use std::{process::Command, sync::Arc};
use tokio::sync::mpsc;
use tray_icon::{
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
    Icon, TrayIcon, TrayIconBuilder,
};
use twitch_miner::core::twitch::ClaimedReward;

fn keep_running(mining: bool, available: bool, enabled: bool) -> bool {
    mining && available && enabled
}

fn line(value: &str, limit: usize) -> String {
    let mut chars = value.chars().map(|c| if c.is_control() { ' ' } else { c });
    let mut text: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() {
        text.push('…');
    }
    text
}

fn progress_text(current: &NowMining) -> (String, String) {
    (
        format!(
            "{} · {}",
            line(&current.game, 32),
            line(&current.channel, 20)
        ),
        format!(
            "{} · {}",
            line(&current.reward.name, 38),
            current.reward.watch_time()
        ),
    )
}

fn alert(claim: &ClaimedReward, enabled: bool) -> Option<(String, String)> {
    enabled.then(|| {
        (
            line(&claim.game, 64),
            format!(
                "{} ({}/{})",
                line(&claim.reward, 160),
                claim.claimed,
                claim.total
            ),
        )
    })
}

const DISPLAY: &str = r#"on run argv
    display notification (item 3 of argv) with title (item 1 of argv) subtitle (item 2 of argv)
end run"#;

fn notification_command(title: &str, subtitle: &str, body: &str) -> Command {
    let mut command = Command::new("/usr/bin/osascript");
    command.args(["-e", DISPLAY, "--", title, subtitle, body]);
    command
}

fn menu_icon(svg: &[u8], cx: &App) -> anyhow::Result<Icon> {
    const HEIGHT_POINTS: f64 = 18.0;

    let image =
        Image::from_bytes(ImageFormat::Svg, svg.to_vec()).to_image_data(cx.svg_renderer())?;
    let mut pixels = image
        .as_bytes(0)
        .ok_or_else(|| anyhow::anyhow!("Missing menu icon frame"))?
        .to_vec();
    // macOS tints template images from the alpha channel for the current menu bar.
    let (rgba, _) = pixels.as_chunks_mut::<4>();
    for pixel in rgba {
        pixel[..3].fill(0);
    }
    let size = image.size(0);
    let height = u32::from(size.height);
    Ok(Icon::from_rgba_with_scale(
        pixels,
        size.width.into(),
        height,
        f64::from(height) / HEIGHT_POINTS,
    )?)
}

struct Tray {
    icon: TrayIcon,
    idle_icon: Icon,
    active_icon: Icon,
    status: MenuItem,
    detail: MenuItem,
    toggle: MenuItem,
    active: bool,
}

impl Tray {
    fn create(window: &Window, cx: &mut Context<Glosser>) -> anyhow::Result<Self> {
        let menu = Menu::new();
        let status = MenuItem::new("Twitch Glosser", false, None);
        let detail = MenuItem::new("Not mining", false, None);
        let toggle = MenuItem::with_id("mining", "Start mining", false, None);
        menu.append_items(&[
            &status,
            &detail,
            &PredefinedMenuItem::separator(),
            &MenuItem::with_id("show", "Show dashboard", true, None),
            &MenuItem::with_id("hide", "Hide dashboard", true, None),
            &toggle,
            &PredefinedMenuItem::separator(),
            &MenuItem::with_id("quit", "Quit Twitch Glosser", true, None),
        ])?;
        let idle_icon = menu_icon(include_bytes!("../../assets/logos/stream-idle.svg"), cx)?;
        let active_icon = menu_icon(crate::assets::LOGO_BYTES, cx)?;
        let icon = TrayIconBuilder::new()
            .with_icon_templated(idle_icon.clone())
            .with_tooltip("Twitch Glosser")
            .with_menu(Box::new(menu))
            .build()?;
        let (tx, mut rx) = mpsc::unbounded_channel();
        MenuEvent::set_event_handler(Some(Arc::new(move |event| {
            let _ = tx.send(event.id.0);
        })));
        cx.spawn_in(window, async move |this, cx| {
            while let Some(action) = rx.recv().await {
                if this
                    .update_in(cx, |this, window, cx| this.tray_action(&action, window, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Ok(Self {
            icon,
            idle_icon,
            active_icon,
            status,
            detail,
            toggle,
            active: false,
        })
    }

    fn update(&mut self, miner: &Miner, can_start: bool) {
        let (title, detail) = match miner {
            Miner::Active {
                current: Some(now), ..
            } => progress_text(now),
            Miner::Active { status, .. } => ("Twitch Glosser".into(), status.clone()),
            Miner::Stopped => ("Twitch Glosser".into(), "Not mining".into()),
            Miner::Stopping => ("Twitch Glosser".into(), "Stopping mining…".into()),
            Miner::Failed(message) => ("Mining stopped".into(), (*message).into()),
        };
        let active = matches!(miner, Miner::Active { .. });
        if self.active != active {
            let next = if active {
                &self.active_icon
            } else {
                &self.idle_icon
            };
            if self.icon.set_icon_templated(Some(next.clone())).is_ok() {
                self.active = active;
            }
        }
        self.status.set_text(&title);
        self.detail.set_text(&detail);
        self.toggle.set_enabled(active || can_start);
        self.toggle.set_text(if active {
            "Stop mining"
        } else {
            "Start mining"
        });
        let _ = self.icon.set_tooltip(Some(format!("{title}\n{detail}")));
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        MenuEvent::set_event_handler(None);
    }
}

#[derive(Clone, Copy)]
pub enum AlertStatus {
    Ready,
    Sending,
    Submitted,
    Failed,
}

impl AlertStatus {
    pub fn message(self) -> &'static str {
        match self {
            Self::Ready => "Allow notifications from Script Editor in macOS settings.",
            Self::Sending => "Sending notification…",
            Self::Submitted => "Sent to macOS. If missing, check Script Editor notifications.",
            Self::Failed => "Notification failed. Check macOS notification settings.",
        }
    }
}

pub struct Desktop {
    tray: Option<Tray>,
    alerts: mpsc::Sender<Command>,
    pub alert_status: AlertStatus,
}

impl Desktop {
    pub fn new(window: &Window, cx: &mut Context<Glosser>) -> Self {
        let tray = Tray::create(window, cx)
            .map_err(|err| eprintln!("Menu bar unavailable: {err}"))
            .ok();
        let (alerts, mut queue) = mpsc::channel::<Command>(16);
        cx.spawn(async move |this, cx| {
            while let Some(mut command) = queue.recv().await {
                let success = cx
                    .background_spawn(async move {
                        command.output().is_ok_and(|result| result.status.success())
                    })
                    .await;
                if this
                    .update(cx, |this, cx| {
                        this.desktop.alert_status = if success {
                            AlertStatus::Submitted
                        } else {
                            AlertStatus::Failed
                        };
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        cx.observe_self(|this, _| this.sync_tray()).detach();
        Self {
            tray,
            alerts,
            alert_status: AlertStatus::Ready,
        }
    }

    pub fn available(&self) -> bool {
        self.tray.is_some()
    }

    pub fn claimed(&mut self, claim: &ClaimedReward, enabled: bool) {
        if let Some((game, reward)) = alert(claim, enabled) {
            self.send("Twitch Glosser · Drop claimed", &game, &reward);
        }
    }

    pub fn test_alert(&mut self) {
        self.send(
            "Twitch Glosser",
            "Test notification",
            "You’ll see a notification here when Twitch confirms a drop.",
        );
    }

    fn send(&mut self, title: &str, subtitle: &str, body: &str) {
        self.alert_status = match self
            .alerts
            .try_send(notification_command(title, subtitle, body))
        {
            Ok(()) => AlertStatus::Sending,
            Err(_) => AlertStatus::Failed,
        };
    }
}

impl Glosser {
    fn can_start_from_tray(&self) -> bool {
        self.source != Source::SignedOut
            && self.panel.is_none()
            && self.editor.is_none()
            && self.miner.can_start(&self.inventory)
            && priorities::validate(&self.settings, &self.inventory).is_ok()
    }

    pub fn sync_tray(&mut self) {
        let can_start = self.can_start_from_tray();
        if let Some(tray) = &mut self.desktop.tray {
            tray.update(&self.miner, can_start);
        }
    }

    pub fn closes_to_tray(&self) -> bool {
        keep_running(
            matches!(self.miner, Miner::Active { .. }),
            self.desktop.available(),
            self.settings.background_mining(),
        )
    }

    fn tray_action(&mut self, action: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing {
            return;
        }
        match action {
            "show" => {
                cx.activate(true);
                window.activate_window();
            }
            "hide" => cx.hide(),
            "mining"
                if matches!(self.miner, Miner::Active { .. }) || self.can_start_from_tray() =>
            {
                self.toggle_mining(cx)
            }
            "quit" => self.quit(cx),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests;
