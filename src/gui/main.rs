#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod account;
mod artwork;
mod assets;
mod desktop;
mod inventory;
mod mining;
mod model;
mod monitor;
mod priorities;
#[cfg(unix)]
mod shutdown;
mod updates;
mod view;

use account::{Panel, Source};
use assets::Assets;
use gpui::{
    prelude::*, px, size, App, Application, Bounds, Context, Entity, FocusHandle, KeyDownEvent,
    ScrollHandle, TitlebarOptions, Window, WindowBounds, WindowOptions,
};
use gpui_component::{
    input::{InputEvent, InputState},
    Root, Theme, ThemeMode,
};
use inventory::Inventory;
use mining::{Miner, Session};
use monitor::{Monitor, Page};
use twitch_miner::settings::Settings;
use updates::{Check, Updates};

const APP_NAME: &str = "Glosser";
const APP_ID: &str = "app.glosser.desktop";

struct Glosser {
    inventory: Inventory,
    artwork: artwork::Artwork,
    source: Source,
    panel: Option<Panel>,
    miner: Miner,
    monitor: Monitor,
    desktop: desktop::Desktop,
    updates: Updates,
    worker: Option<mining::Worker>,
    closing: bool,
    settings: Settings,
    editor: Option<priorities::Editor>,
    priority_scroll: ScrollHandle,
    proxy: Entity<InputState>,
    exclusion: Entity<InputState>,
    search: Entity<InputState>,
    history_search: Entity<InputState>,
    focus: FocusHandle,
    gauge: view::Motion,
    list_scroll: gpui::UniformListScrollHandle,
    monitor_scroll: ScrollHandle,
    channel_scroll: gpui::UniformListScrollHandle,
    history_scroll: gpui::UniformListScrollHandle,
    detail_scroll: ScrollHandle,
}

impl Glosser {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut search_input = |cx: &mut Context<Self>| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("Search games or drops")
                    .clean_on_escape()
            })
        };
        let search = search_input(cx);
        let history_search = search_input(cx);
        cx.subscribe(&search, |this, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.inventory.search(&input.read(cx).value());
                this.reveal_selection();
                cx.notify();
            }
        })
        .detach();

        cx.subscribe(&history_search, |this, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.inventory.search_history(&input.read(cx).value());
                this.reveal_history();
                cx.notify();
            }
        })
        .detach();

        #[cfg(unix)]
        shutdown::install(cx);
        let weak = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            weak.update(cx, |this, cx| this.window_close(window, cx))
                .unwrap_or(true)
        });
        cx.on_app_quit(|this, _| {
            this.panel = None;
            this.updates = Updates::default();
            this.miner.stop();
            if let Some(worker) = this.worker.take() {
                worker.finish();
            }
            async {}
        })
        .detach();
        let focus = cx.focus_handle();
        focus.focus(window);
        let mut this = Self {
            inventory: Inventory::default(),
            artwork: artwork::Artwork::new(cx),
            source: Source::detect(),
            panel: None,
            miner: Miner::default(),
            monitor: Monitor::default(),
            desktop: desktop::Desktop::new(window, cx),
            updates: Updates::default(),
            worker: None,
            closing: false,
            settings: Settings::load(),
            editor: None,
            priority_scroll: ScrollHandle::new(),
            proxy: cx.new(|cx| {
                InputState::new(window, cx)
                    .masked(true)
                    .placeholder("No custom proxy")
            }),
            exclusion: cx.new(|cx| InputState::new(window, cx).placeholder("Exact game name")),
            search,
            history_search,
            focus,
            gauge: Default::default(),
            list_scroll: gpui::UniformListScrollHandle::new(),
            monitor_scroll: ScrollHandle::new(),
            channel_scroll: gpui::UniformListScrollHandle::new(),
            history_scroll: gpui::UniformListScrollHandle::new(),
            detail_scroll: ScrollHandle::new(),
        };
        this.sync_tray();
        Theme::change(ThemeMode::Dark, None, cx);
        this.inventory.set_exclusions(this.settings.exclude());
        this.refresh(cx);
        this.check_for_updates(Check::Startup, cx);
        cx.spawn(async move |this, cx| loop {
            let elapsed = chrono::Utc::now().timestamp_millis().rem_euclid(60_000);
            cx.background_executor()
                .timer(std::time::Duration::from_millis((60_000 - elapsed) as u64))
                .await;
            if this
                .update(cx, |this, cx| {
                    this.check_for_updates(Check::Scheduled, cx);
                    if this.inventory.snapshot().is_some() {
                        let selected = this.inventory.selected.clone();
                        if this.inventory.tick(chrono::Utc::now()) {
                            if selected != this.inventory.selected {
                                this.reveal_selection();
                            } else {
                                this.reveal_row();
                            }
                        }
                        cx.notify();
                    }
                })
                .is_err()
            {
                break;
            }
        })
        .detach();
        this
    }

    fn window_close(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
        if !self.closing && self.closes_to_background() {
            desktop::hide_dashboard(window, cx);
            return false;
        }
        self.request_close(cx)
    }

    fn close_dashboard(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.window_close(window, cx) {
            cx.quit();
        }
    }

    fn quit(&mut self, cx: &mut Context<Self>) {
        if self.request_close(cx) {
            cx.quit();
        }
    }

    fn request_close(&mut self, cx: &mut Context<Self>) -> bool {
        self.closing = true;
        self.updates = Updates::default();
        cx.notify();
        self.miner.request_close()
    }

    fn toggle_mining(&mut self, cx: &mut Context<Self>) {
        if self.closing {
            return;
        }
        if !self.miner.can_start(&self.inventory) {
            self.miner.stop();
            self.inventory.update_mining(None, None);
            cx.notify();
            return;
        }
        let (session, worker, mut events) =
            match mining::session_settings(self.settings.clone(), &self.inventory)
                .and_then(Session::start)
            {
                Ok(worker) => worker,
                Err(error) => {
                    self.monitor.log(error);
                    self.miner = Miner::Failed(error);
                    cx.notify();
                    return;
                }
            };
        self.monitor.log("Starting mining…");
        self.worker = Some(worker);
        self.miner = Miner::Active {
            session,
            status: "Starting mining…".into(),
            connected: false,
            current: None,
        };
        cx.notify();
        cx.spawn(async move |this, cx| loop {
            let event = events.recv().await;
            let finished = event.is_none();
            let updated = this.update(cx, |this, cx| {
                let event = match event {
                    Some(event) => event,
                    None => {
                        let Some(worker) = this.worker.take() else {
                            return;
                        };
                        worker.finish()
                    }
                };
                let previous = this.inventory.selected.clone();
                if let mining::Event::Claimed(claim) = &event {
                    if !this.closing && matches!(this.miner, Miner::Active { .. }) {
                        this.desktop
                            .claimed(claim, this.settings.tray_notifications());
                    }
                }
                if matches!(this.miner, Miner::Active { .. }) || finished {
                    this.monitor.record(&event);
                }
                this.miner.apply(&mut this.inventory, event);
                if finished && matches!(this.panel, Some(Panel::SigningOut)) {
                    this.finish_sign_out();
                }
                if finished && this.closing {
                    cx.quit();
                    return;
                }
                if previous != this.inventory.selected {
                    this.reveal_selection();
                }
                cx.notify();
            });
            if finished || updated.is_err() {
                break;
            }
        })
        .detach();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.panel.is_some()
            || self.source == Source::SignedOut
            || self.closing
            || self.inventory.loading
            || matches!(self.miner, Miner::Stopping)
        {
            return;
        }
        if let Miner::Active { session, .. } = &self.miner {
            if session.refresh() {
                self.monitor.log("Requested an inventory refresh.");
                self.inventory.loading = true;
                cx.notify();
            }
            return;
        }
        self.inventory.loading = true;
        cx.notify();
        let task = cx.background_spawn(async { model::load_inventory() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let previous = this.inventory.selected.clone();
                match &result {
                    Ok(data) => this.monitor.log(format!(
                        "Loaded {} campaigns · {} linked",
                        data.campaigns.len(),
                        data.campaigns.iter().filter(|c| c.linked).count()
                    )),
                    Err(message) => this.monitor.log(*message),
                }
                this.inventory.finish(result);
                if previous != this.inventory.selected {
                    this.reveal_selection();
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_settings(
        &mut self,
        section: priorities::Section,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus.focus(window);
        self.priority_scroll.set_offset(Default::default());
        if let Some(editor) = &mut self.editor {
            editor.section = section;
        } else {
            self.proxy.update(cx, |input, cx| {
                input.set_value(
                    self.settings.proxy().unwrap_or_default().to_owned(),
                    window,
                    cx,
                )
            });
            self.exclusion
                .update(cx, |input, cx| input.set_value("", window, cx));
            self.editor = Some(priorities::Editor {
                section,
                draft: self.settings.clone(),
                error: None,
            });
        }
        cx.notify();
    }

    fn save_settings(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        let proxy = match priorities::proxy_value(&self.proxy.read(cx).value()) {
            Ok(proxy) => proxy,
            Err(message) => {
                editor.section = priorities::Section::General;
                editor.error = Some(message);
                cx.notify();
                return;
            }
        };
        if proxy.as_deref() != editor.draft.proxy() {
            editor.draft.set_proxy(proxy);
        }
        match self
            .miner
            .save_settings(&self.settings, &mut editor.draft, &self.inventory)
        {
            Ok(()) => {
                self.monitor.log("Settings saved.");
                let restart_checks = editor.draft.check_for_updates()
                    != self.settings.check_for_updates()
                    || editor.draft.proxy() != self.settings.proxy();
                self.settings = self.editor.take().unwrap().draft;
                if restart_checks {
                    self.updates = Updates::default();
                    self.check_for_updates(Check::Scheduled, cx);
                }
                self.inventory.set_exclusions(self.settings.exclude());
                self.reveal_selection();
            }
            Err(message) => editor.error = Some(message),
        }
        cx.notify();
    }

    fn reveal_selection(&self) {
        self.detail_scroll.set_offset(Default::default());
        self.reveal_row();
    }

    fn reveal_history(&self) {
        if !self.inventory.history_indices().is_empty() {
            self.history_scroll
                .scroll_to_item(0, gpui::ScrollStrategy::Top);
        }
    }

    fn reveal_row(&self) {
        let index = self
            .inventory
            .visible()
            .position(|c| self.inventory.is_selected(c));
        self.list_scroll
            .scroll_to_item(index.unwrap_or_default(), gpui::ScrollStrategy::Center);
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        match key.key.as_str() {
            "escape" if self.panel.as_ref().is_some_and(Panel::cancellable) => {
                self.dismiss_account_panel(window, cx);
            }
            "enter"
                if self.source == Source::SignedOut
                    && self.panel.is_none()
                    && self.editor.is_none() =>
            {
                self.account_action(window, cx)
            }
            "escape" if self.editor.is_some() => {
                self.editor = None;
                cx.notify();
            }
            "f" if self.panel.is_none() && self.editor.is_none() && key.modifiers.secondary() => {
                let search = if self.monitor.page == Page::History {
                    &self.history_search
                } else {
                    self.monitor.page = Page::Campaigns;
                    &self.search
                };
                search.update(cx, |input, cx| input.focus(window, cx));
                cx.notify();
            }
            "r" if key.modifiers.secondary() => self.refresh(cx),
            "w" if key.modifiers.secondary() => self.close_dashboard(window, cx),
            "q" if key.modifiers.secondary() => self.quit(cx),
            "up" | "down" | "left" | "right"
                if self.panel.is_none()
                    && self.editor.is_none()
                    && self.monitor.page == Page::Campaigns
                    && !key.modifiers.shift
                    && (self.focus.is_focused(window)
                        || matches!(key.key.as_str(), "up" | "down")) =>
            {
                let Some(index) = self
                    .inventory
                    .visible()
                    .position(|c| self.inventory.is_selected(c))
                else {
                    return;
                };
                let next = view::neighbor(index, self.inventory.visible().count(), &key.key);
                let id = self.inventory.visible().nth(next).map(|c| c.id.clone());
                if let Some(id) = id {
                    self.inventory.selected = Some(id);
                    self.reveal_selection();
                    cx.notify();
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }
}

fn main() {
    #[cfg(target_os = "linux")]
    if let Err(error) = desktop::prepare_display() {
        eprintln!("{APP_NAME} could not start: {error:#}");
        std::process::exit(1);
    }

    if let Err(error) = account::prepare_storage() {
        desktop::report_startup_error(&format!(
            "Glosser could not prepare your data. Check that the folder is writable.\n{error:#}"
        ));
        std::process::exit(1);
    }

    Application::new().with_assets(Assets).run(|cx: &mut App| {
        gpui_component::init(cx);
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let bounds = Bounds::centered(None, size(px(1040.), px(720.)), cx);
        let options = WindowOptions {
            app_id: Some(APP_ID.into()),
            #[cfg(target_os = "linux")]
            window_decorations: (cx.compositor_name() == "Wayland")
                .then_some(gpui::WindowDecorations::Client),
            titlebar: Some(TitlebarOptions {
                title: Some(APP_NAME.into()),
                ..Default::default()
            }),
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(810.), px(510.))),
            ..Default::default()
        };
        if let Err(error) = cx.open_window(options, |window, cx| {
            #[cfg(target_os = "linux")]
            window.set_window_title(APP_NAME);
            let view = cx.new(|cx| Glosser::new(window, cx));
            cx.new(|cx| Root::new(view, window, cx))
        }) {
            desktop::report_startup_error(&format!(
                "{APP_NAME} could not open a window: {error:#}"
            ));
            std::process::exit(1);
        }
        cx.activate(true);
    });
}
