mod github;

use crate::Glosser;
use gpui::{AppContext, Context};
use semver::Version;
use std::time::{Duration, Instant};
use tokio_util::sync::{CancellationToken, DropGuard};

pub(super) const RELEASES_URL: &str = "https://github.com/KiefBC/glosser/releases/latest";
const INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
const RETRY: Duration = Duration::from_secs(60 * 60);

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Check {
    Startup,
    Scheduled,
    Manual,
}

#[derive(Default)]
enum Status {
    #[default]
    Idle,
    Checking {
        _cancel: DropGuard,
    },
    Checked(Instant),
    Failed(Instant),
}

#[derive(Default)]
pub(super) struct Updates {
    status: Status,
    // Keep the last known release visible while rechecking or temporarily offline.
    available: Option<Version>,
}

impl Updates {
    pub(super) fn available(&self) -> Option<&Version> {
        self.available.as_ref()
    }

    pub(super) fn checking(&self) -> bool {
        matches!(self.status, Status::Checking { .. })
    }

    pub(super) fn message(&self) -> String {
        match &self.status {
            Status::Idle => concat!("Installed version v", env!("CARGO_PKG_VERSION")).into(),
            Status::Checking { .. } => "Checking GitHub for updates…".into(),
            Status::Failed(_) => "Couldn’t check for updates. Try again later.".into(),
            Status::Checked(_) => match self.available() {
                Some(version) => format!("Glosser v{version} is available."),
                None => "Glosser is up to date.".into(),
            },
        }
    }

    fn begin(&mut self, check: Check, enabled: bool, now: Instant) -> Option<CancellationToken> {
        let due = match self.status {
            Status::Idle => true,
            Status::Checking { .. } => return None,
            Status::Checked(next) | Status::Failed(next) => now >= next,
        };
        if check != Check::Manual && (!enabled || !due) {
            return None;
        }
        let cancel = CancellationToken::new();
        self.status = Status::Checking {
            _cancel: cancel.clone().drop_guard(),
        };
        Some(cancel)
    }

    fn finish(
        &mut self,
        result: anyhow::Result<Option<Version>>,
        now: Instant,
    ) -> Option<&Version> {
        let Ok(available) = result else {
            self.status = Status::Failed(now + RETRY);
            return None;
        };
        self.status = Status::Checked(now + INTERVAL);
        if self.available == available {
            return None;
        }
        self.available = available;
        self.available()
    }
}

impl Glosser {
    pub(super) fn check_for_updates(&mut self, check: Check, cx: &mut Context<Self>) {
        if self.closing {
            return;
        }
        let Some(cancel) =
            self.updates
                .begin(check, self.settings.check_for_updates(), Instant::now())
        else {
            return;
        };
        let proxy = self.settings.proxy().map(str::to_owned);
        cx.notify();
        cx.spawn(async move |this, cx| {
            if check == Check::Startup {
                // Let the window gain focus before deciding whether to send a
                // desktop alert. A background window may never draw another frame.
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if cancel.is_cancelled() {
                    return;
                }
            }
            let request = cancel.clone();
            let result = cx
                .background_spawn(async move { github::check(proxy.as_deref(), &request) })
                .await;
            let _ = this.update(cx, |this, cx| {
                // Saving a different proxy or disabling checks invalidates the old result.
                if this.closing || cancel.is_cancelled() {
                    return;
                }
                if let Some(version) = this.updates.finish(result, Instant::now()) {
                    if check != Check::Manual
                        && this.settings.tray_notifications()
                        && cx.active_window().is_none()
                    {
                        this.desktop.update_available(version);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_at_startup_and_daily_without_overlapping_requests() {
        let now = Instant::now();
        let mut updates = Updates::default();
        assert!(updates.begin(Check::Startup, true, now).is_some());
        assert!(updates.checking());
        assert!(updates.begin(Check::Manual, true, now).is_none());
        assert!(updates
            .begin(Check::Scheduled, true, now + INTERVAL)
            .is_none());
        updates.finish(Ok(None), now);
        assert!(!updates.checking());
        let early = now + INTERVAL - Duration::from_secs(1);
        assert!(updates.begin(Check::Scheduled, true, early).is_none());
        assert!(updates
            .begin(Check::Scheduled, true, now + INTERVAL)
            .is_some());
    }

    #[test]
    fn opting_out_stops_the_current_request_but_allows_manual_checks() {
        let now = Instant::now();
        let mut updates = Updates::default();
        let request = updates.begin(Check::Startup, true, now).unwrap();
        updates = Updates::default();
        assert!(request.is_cancelled());
        assert!(updates.begin(Check::Startup, false, now).is_none());
        assert!(updates.begin(Check::Manual, false, now).is_some());
        updates.finish(Ok(None), now);
        assert!(updates
            .begin(Check::Scheduled, false, now + INTERVAL)
            .is_none());
    }

    #[test]
    fn failure_keeps_the_link_and_retry_only_alerts_for_a_new_version() {
        let now = Instant::now();
        let mut updates = Updates::default();
        let version = Version::new(1, 3, 0);
        updates.begin(Check::Startup, true, now).unwrap();
        assert_eq!(
            updates.finish(Ok(Some(version.clone())), now),
            Some(&version)
        );
        updates.begin(Check::Manual, true, now).unwrap();
        assert_eq!(updates.finish(Err(anyhow::anyhow!("offline")), now), None);
        assert_eq!(updates.available(), Some(&version));
        assert!(updates.begin(Check::Scheduled, true, now).is_none());
        updates.begin(Check::Scheduled, true, now + RETRY).unwrap();
        assert_eq!(updates.finish(Ok(Some(version)), now + RETRY), None);
        updates
            .begin(Check::Scheduled, true, now + RETRY + INTERVAL)
            .unwrap();
        assert!(updates
            .finish(Ok(Some(Version::new(1, 3, 1))), now + RETRY + INTERVAL)
            .is_some());
    }
}
