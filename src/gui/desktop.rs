#[cfg(target_os = "linux")]
mod linux;
mod notifications;

#[cfg(target_os = "linux")]
pub(crate) use linux::prepare_display;

use crate::{
    mining::{Miner, NowMining},
    priorities, Glosser, Source, APP_NAME,
};
use gpui::{App, AppContext, Context, Image, ImageFormat, Window};
use notifications::Alert;
use std::sync::Arc;
use tokio::sync::mpsc;
use tray_icon::{
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
    Icon, TrayIcon, TrayIconBuilder,
};
use twitch_miner::core::twitch::ClaimedReward;

pub fn report_startup_error(message: &str) {
    eprintln!("{message}");
    // A Windows GUI executable launched from Explorer has no console.
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR};
        let message: Vec<_> = message.encode_utf16().chain([0]).collect();
        let title: Vec<_> = APP_NAME.encode_utf16().chain([0]).collect();
        // Both UTF-16 strings are NUL-terminated and live for the synchronous call.
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                message.as_ptr(),
                title.as_ptr(),
                MB_ICONERROR,
            )
        };
    }
}

pub const HIDE_LABEL: &str = if cfg!(target_os = "linux") {
    "Minimize dashboard"
} else {
    "Hide dashboard"
};

pub const BACKGROUND_HELP: &str = if cfg!(target_os = "macos") {
    "Reopen Glosser from the menu bar. Quit always stops mining."
} else if cfg!(windows) {
    "Reopen Glosser from the system tray. Quit always stops mining."
} else {
    "Minimize while mining. Restore Glosser from the taskbar or window switcher."
};

#[cfg(target_os = "macos")]
pub fn hide_dashboard(_window: &Window, cx: &App) {
    cx.hide();
}

#[cfg(not(target_os = "macos"))]
pub fn hide_dashboard(window: &Window, _cx: &App) {
    #[cfg(windows)]
    if set_visible(window, false) {
        return;
    }
    // A Wayland compositor may refuse an activation request. Keep the window
    // in the switcher, including on desktops without a StatusNotifier host.
    window.minimize_window();
}

#[cfg(windows)]
fn set_visible(window: &Window, visible: bool) -> bool {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindowAsync, SW_HIDE, SW_SHOW};

    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return false;
    };
    let RawWindowHandle::Win32(win32) = handle.as_raw() else {
        return false;
    };
    let command = if visible { SW_SHOW } else { SW_HIDE };
    // The borrowed handle belongs to this live GPUI window. Post the operation
    // so WM_CLOSE can finish before Windows dispatches the visibility change.
    unsafe { ShowWindowAsync(win32.hwnd.get() as _, command) != 0 }
}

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

fn menu_icon(active: bool, cx: &App) -> anyhow::Result<Icon> {
    const HEIGHT_POINTS: f64 = 18.0;

    let svg = if active {
        crate::assets::LOGO_BYTES
    } else {
        include_bytes!("../../assets/logos/stream-idle.svg")
    };
    let image =
        Image::from_bytes(ImageFormat::Svg, svg.to_vec()).to_image_data(cx.svg_renderer())?;
    let mut pixels = image
        .as_bytes(0)
        .ok_or_else(|| anyhow::anyhow!("Missing menu icon frame"))?
        .to_vec();
    // macOS tints the alpha mask. Use solid colors at small tray sizes elsewhere.
    let color = if cfg!(target_os = "macos") {
        [0; 3]
    } else if active {
        [0x45, 0x77, 0xd2]
    } else {
        [0xb0, 0xb2, 0xbf]
    };
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel[..3].copy_from_slice(&color);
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

#[derive(PartialEq)]
struct MenuState {
    title: String,
    detail: String,
    active: bool,
    can_toggle: bool,
}

impl MenuState {
    fn new(miner: &Miner, can_start: bool) -> Self {
        let (title, detail) = match miner {
            Miner::Active {
                current: Some(now), ..
            } => progress_text(now),
            Miner::Active { status, .. } => (APP_NAME.into(), line(status, 80)),
            Miner::Stopped => (APP_NAME.into(), "Not mining".into()),
            Miner::Stopping => (APP_NAME.into(), "Stopping mining…".into()),
            Miner::Failed(message) => ("Mining stopped".into(), (*message).into()),
        };
        let active = matches!(miner, Miner::Active { .. });
        Self {
            title,
            detail,
            active,
            can_toggle: active || can_start,
        }
    }

    fn tooltip(&self) -> String {
        let mut tip = format!("{}\n{}", self.title, self.detail);
        // NOTIFYICONDATAW includes space for a terminating NUL in its 128 UTF-16 units.
        if cfg!(windows) {
            let mut units = 0;
            if let Some((end, _)) = tip.char_indices().find(|(_, c)| {
                units += c.len_utf16();
                units > 127
            }) {
                tip.truncate(end);
            }
        }
        tip
    }
}

struct Tray {
    icon: TrayIcon,
    idle_icon: Icon,
    active_icon: Icon,
    icon_active: bool,
    status: MenuItem,
    detail: MenuItem,
    toggle: MenuItem,
    last: Option<MenuState>,
}

impl Tray {
    fn create(window: &Window, cx: &mut Context<Glosser>) -> anyhow::Result<Self> {
        let menu = Menu::new();
        let status = MenuItem::new(APP_NAME, false, None);
        let detail = MenuItem::new("Not mining", false, None);
        let toggle = MenuItem::with_id("mining", "Start mining", false, None);
        menu.append_items(&[
            &status,
            &detail,
            &PredefinedMenuItem::separator(),
            &MenuItem::with_id("show", "Show dashboard", true, None),
            &MenuItem::with_id("hide", HIDE_LABEL, true, None),
            &toggle,
            &PredefinedMenuItem::separator(),
            &MenuItem::with_id("quit", "Quit Glosser", true, None),
        ])?;
        let idle_icon = menu_icon(false, cx)?;
        let active_icon = menu_icon(true, cx)?;
        let builder = TrayIconBuilder::new().with_id(crate::APP_ID);
        #[cfg(target_os = "linux")]
        let builder = builder.with_title(APP_NAME);
        #[cfg(target_os = "macos")]
        let builder = builder.with_icon_templated(idle_icon.clone());
        #[cfg(not(target_os = "macos"))]
        let builder = builder.with_icon(idle_icon.clone());
        #[cfg(windows)]
        let builder = builder.with_menu_on_left_click(false);
        let icon = builder
            .with_tooltip(APP_NAME)
            .with_menu(Box::new(menu))
            .build()?;
        let (tx, mut rx) = mpsc::unbounded_channel();
        #[cfg(not(target_os = "macos"))]
        {
            use tray_icon::{MouseButton, MouseButtonState, TrayIconEvent};
            let show = tx.clone();
            TrayIconEvent::set_event_handler(Some(move |event| {
                if matches!(
                    event,
                    TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    }
                ) {
                    let _ = show.send(String::from("show"));
                }
            }));
        }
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
            icon_active: false,
            status,
            detail,
            toggle,
            last: None,
        })
    }

    fn update(&mut self, miner: &Miner, can_start: bool) {
        let state = MenuState::new(miner, can_start);
        if self.icon_active != state.active {
            let next = if state.active {
                &self.active_icon
            } else {
                &self.idle_icon
            };
            #[cfg(target_os = "macos")]
            let result = self.icon.set_icon_templated(Some(next.clone()));
            #[cfg(not(target_os = "macos"))]
            let result = self.icon.set_icon(Some(next.clone()));
            if result.is_ok() {
                self.icon_active = state.active;
            }
        }
        if self.last.as_ref() == Some(&state) {
            return;
        }
        // Muda treats a single ampersand as a menu accelerator.
        self.status.set_text(state.title.replace('&', "&&"));
        self.detail.set_text(state.detail.replace('&', "&&"));
        self.toggle.set_enabled(state.can_toggle);
        self.toggle.set_text(if state.active {
            "Stop mining"
        } else {
            "Start mining"
        });
        let _ = self.icon.set_tooltip(Some(state.tooltip()));
        self.last = Some(state);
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
            Self::Ready if cfg!(target_os = "macos") => {
                "Allow notifications from Script Editor in macOS settings."
            }
            Self::Ready => "Check that desktop notifications are enabled.",
            Self::Sending => "Sending notification…",
            Self::Submitted if cfg!(target_os = "macos") => {
                "Sent to macOS. If missing, check Script Editor notifications."
            }
            Self::Submitted => "Sent. If missing, check your system notification settings.",
            Self::Failed => "Notification failed. Check your system notification settings.",
        }
    }
}

pub struct Desktop {
    tray: Option<Tray>,
    alerts: mpsc::Sender<Alert>,
    pub alert_status: AlertStatus,
}

impl Desktop {
    pub fn new(window: &Window, cx: &mut Context<Glosser>) -> Self {
        let tray = Tray::create(window, cx)
            .map_err(|err| eprintln!("Tray unavailable: {err}"))
            .ok();
        let (alerts, mut queue) = mpsc::channel::<Alert>(16);
        cx.spawn(async move |this, cx| {
            while let Some(alert) = queue.recv().await {
                let success = cx.background_spawn(async move { alert.show() }).await;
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

    pub fn can_background(&self) -> bool {
        cfg!(target_os = "linux") || self.tray.is_some()
    }

    pub fn claimed(&mut self, claim: &ClaimedReward, enabled: bool) {
        if let Some((game, reward)) = alert(claim, enabled) {
            self.send("Glosser · Drop claimed", game, reward);
        }
    }

    pub(super) fn update_available(&mut self, version: &semver::Version) {
        self.send(
            APP_NAME,
            format!("Glosser v{version} is available"),
            "Open the dashboard to view the release on GitHub.".into(),
        );
    }

    pub fn test_alert(&mut self) {
        self.send(
            APP_NAME,
            "Test notification".into(),
            "You’ll see alerts here for claimed drops and new versions.".into(),
        );
    }

    fn send(&mut self, title: &'static str, subtitle: String, body: String) {
        self.alert_status = match self.alerts.try_send(Alert {
            title,
            subtitle,
            body,
        }) {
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
        let can_start = self.desktop.tray.is_some() && self.can_start_from_tray();
        if let Some(tray) = &mut self.desktop.tray {
            tray.update(&self.miner, can_start);
        }
    }

    pub fn closes_to_background(&self) -> bool {
        keep_running(
            matches!(self.miner, Miner::Active { .. }),
            self.desktop.can_background(),
            self.settings.background_mining(),
        )
    }

    fn tray_action(&mut self, action: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing {
            return;
        }
        match action {
            "show" => {
                #[cfg(windows)]
                set_visible(window, true);
                cx.activate(true);
                window.activate_window();
            }
            "hide" => hide_dashboard(window, cx),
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
