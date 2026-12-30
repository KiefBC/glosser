use crate::{
    model::{self, Dashboard, Reward},
    priorities,
};
use chrono::Utc;
use std::{sync::Arc, time::Duration};
use tokio::{
    runtime::Builder,
    sync::{mpsc, oneshot, watch, Mutex},
    time::timeout,
};
use twitch_miner::{
    constants::{PriorityMode, State},
    core::twitch::{ClaimedReward, InventoryStatus, TwitchClient},
    settings::Settings,
};

type Client = Arc<Mutex<TwitchClient>>;
type Outcome = Result<(), &'static str>;

enum Command {
    Refresh,
    Switch(i64),
    Apply(Box<Settings>),
}

pub struct Session {
    commands: mpsc::Sender<Command>,
    _stop: oneshot::Sender<()>,
}

pub struct NowMining {
    pub game: String,
    pub channel: String,
    pub campaign_id: String,
    pub reward: Reward,
}

#[derive(Clone, PartialEq, Eq)]
pub struct ChannelRow {
    pub id: i64,
    pub name: String,
    pub game: String,
    pub status: &'static str,
    pub viewers: Option<i64>,
    pub drops: bool,
    pub watching: bool,
    pub eligible: bool,
}

fn channel_rows(client: &TwitchClient) -> Vec<ChannelRow> {
    let current = *client.watching_channel.read();
    let ready = matches!(client.state(), State::Idle | State::Restart);
    let mut rows: Vec<_> = client
        .channels
        .iter()
        .map(|(&id, channel)| {
            let watching = current == Some(id);
            let Ok(channel) = channel.try_lock() else {
                return ChannelRow {
                    id,
                    name: format!("Channel {id}"),
                    game: String::new(),
                    status: "Updating",
                    viewers: None,
                    drops: false,
                    watching,
                    eligible: false,
                };
            };
            ChannelRow {
                id,
                name: channel.name().to_owned(),
                game: channel.game().map(|game| game.name).unwrap_or_default(),
                status: if channel.online() {
                    "Online"
                } else if channel.pending_online() {
                    "Pending"
                } else {
                    "Offline"
                },
                viewers: channel.viewers(),
                drops: channel.drops_enabled(),
                watching,
                eligible: ready && !watching && client.can_watch(&channel),
            }
        })
        .collect();
    rows.sort_by_key(|row| std::cmp::Reverse((row.watching, row.eligible, row.viewers, row.id)));
    rows
}

pub struct Update {
    pub channels: Vec<ChannelRow>,
    pub current: Option<Box<NowMining>>,
    pub status: String,
    pub inventory: Option<Dashboard>,
    pub failed: bool,
    pub refreshing: bool,
}

pub enum Event {
    Changed(Update),
    Connection(bool),
    SwitchRejected,
    Claimed(ClaimedReward),
    Finished(Outcome),
}

pub fn session_settings(
    settings: Settings,
    inventory: &crate::inventory::Inventory,
) -> Result<Settings, &'static str> {
    priorities::validate(&settings, inventory)?;
    Ok(settings)
}

pub struct Worker(std::thread::JoinHandle<Outcome>);

impl Worker {
    pub fn finish(self) -> Event {
        Event::Finished(
            self.0
                .join()
                .unwrap_or(Err("Mining worker stopped unexpectedly.")),
        )
    }
}

impl Session {
    pub fn start(
        settings: Settings,
    ) -> Result<(Self, Worker, mpsc::Receiver<Event>), &'static str> {
        let (sender, commands) = mpsc::channel(4);
        let (stop, cancel) = oneshot::channel();
        let (events, receive) = mpsc::channel(4);
        let worker = std::thread::Builder::new()
            .name("twitch-miner".into())
            .spawn(
                move || match Builder::new_current_thread().enable_all().build() {
                    Ok(runtime) => {
                        let result = runtime.block_on(run(settings, commands, cancel, &events));
                        runtime.shutdown_timeout(Duration::from_secs(1));
                        result
                    }
                    Err(_) => Err("Could not start the mining runtime."),
                },
            )
            .map_err(|_| "Could not start the mining worker.")?;
        Ok((
            Self {
                commands: sender,
                _stop: stop,
            },
            Worker(worker),
            receive,
        ))
    }

    pub fn switch(&self, id: i64) -> bool {
        self.commands.try_send(Command::Switch(id)).is_ok()
    }

    pub fn refresh(&self) -> bool {
        self.commands.try_send(Command::Refresh).is_ok()
    }
}

async fn run(
    settings: Settings,
    commands: mpsc::Receiver<Command>,
    mut cancel: oneshot::Receiver<()>,
    events: &mpsc::Sender<Event>,
) -> Outcome {
    let mut client = TwitchClient::new(crate::account::cookies_path()?, settings).linked_only();
    tokio::select! {
        biased;
        _ = &mut cancel => return Ok(()),
        auth = model::authenticate(&mut client) => auth?,
    }
    client.gql_limiter.spawn_reset_task();
    let pool = client.websocket.clone();
    let changes = client.subscribe_updates();
    let twitch = Arc::new(Mutex::new(client));
    twitch.lock().await.set_self_arc(twitch.clone()).await;
    pool.lock().await.set_twitch_client(twitch.clone());
    let result = drive(&twitch, commands, cancel, changes, events).await;
    release(&twitch).await;
    result
}

async fn drive(
    twitch: &Client,
    commands: mpsc::Receiver<Command>,
    cancel: oneshot::Receiver<()>,
    changes: watch::Receiver<InventoryStatus>,
    events: &mpsc::Sender<Event>,
) -> Outcome {
    let claims = twitch.lock().await.subscribe_claims();
    let run = TwitchClient::run(twitch);
    tokio::pin!(run);
    tokio::select! {
        biased;
        _ = cancel => {},
        result = &mut run => return result.map_err(|_| "Mining stopped. Check Twitch connectivity and try again."),
        _ = observe(twitch, commands, changes, claims, events) => {},
    }
    timeout(Duration::from_secs(4), async {
        let ((), result) = tokio::join!(biased; async { twitch.lock().await.close() }, &mut run);
        result
    })
    .await
    .map_err(|_| "Mining stopped after a shutdown timeout.")?
    .map_err(|_| "Mining stopped with a connection error.")
}

async fn release(twitch: &Client) {
    let (pool, maintenance) = {
        let mut client = twitch.lock().await;
        client.stop_watching();
        client.self_arc.write().await.take();
        client.channels.clear();
        client.clear_inventory();
        (client.websocket.clone(), client.mnt_task.take())
    };
    if let Some(task) = maintenance {
        task.abort();
        let _ = task.await;
    }
    let _ = timeout(Duration::from_secs(3), async {
        pool.lock().await.stop(true).await
    })
    .await;
}

async fn observe(
    twitch: &Client,
    mut commands: mpsc::Receiver<Command>,
    mut changes: watch::Receiver<InventoryStatus>,
    mut claims: mpsc::Receiver<ClaimedReward>,
    events: &mpsc::Sender<Event>,
) {
    let mut revision = None;
    let mut last_channels = Vec::new();
    let mut socket: Option<watch::Receiver<bool>> = None;
    loop {
        tokio::select! {
            command = commands.recv() => {
                let Some(command) = command else { return };
                let mut client = twitch.lock().await;
                match command {
                    Command::Switch(id) => {
                        let accepted = client.request_channel(id);
                        drop(client);
                        if !accepted && events.send(Event::SwitchRejected).await.is_err() {
                            return;
                        }
                    }
                    Command::Refresh => client.change_state(State::InventoryFetch),
                    Command::Apply(settings) => {
                        let network_changed = {
                            let old = client.settings.read();
                            old.proxy() != settings.proxy() || old.connection_quality() != settings.connection_quality()
                        };
                        if network_changed {
                            client.session = None;
                        }
                        *client.settings.write() = *settings;
                        if !matches!(client.state(), State::InventoryFetch | State::GamesUpdate | State::Exit) {
                            client.change_state(State::GamesUpdate);
                        }
                    }
                }
            }
            Some(claim) = claims.recv() => {
                if events.send(Event::Claimed(claim)).await.is_err() {
                    return;
                }
            }
            changed = timeout(Duration::from_secs(10), changes.changed()) => {
                if matches!(changed, Ok(Err(_))) {
                    return;
                }
                let (pool, update) = {
                    let client = twitch.lock().await;
                    if changed.is_err() && !changes.has_changed().unwrap_or(true) && last_channels == channel_rows(&client) {
                        continue;
                    }
                    let status = *changes.borrow_and_update();
                    (client.websocket.clone(), Update::snapshot(&client, status, &mut revision))
                };
                last_channels.clone_from(&update.channels);
                if events.send(Event::Changed(update)).await.is_err() {
                    return;
                }
                if socket.is_none() {
                    socket = pool.lock().await.drops_connection();
                    if let Some(rx) = &mut socket {
                        let connected = *rx.borrow_and_update();
                        if events.send(Event::Connection(connected)).await.is_err() {
                            return;
                        }
                    }
                }
            }
            connected = async {
                let Some(rx) = &mut socket else {
                    return std::future::pending().await;
                };
                rx.changed().await.ok().map(|_| *rx.borrow_and_update())
            } => {
                if connected.is_none() {
                    socket = None;
                }
                if events.send(Event::Connection(connected.unwrap_or(false))).await.is_err() {
                    return;
                }
            }
        }
    }
}

impl Update {
    fn snapshot(
        client: &TwitchClient,
        inventory: InventoryStatus,
        revision: &mut Option<u64>,
    ) -> Self {
        let state = client.state();
        let refreshing = state == State::InventoryFetch;
        let failed = inventory == InventoryStatus::Failed && !refreshing;
        let current = if state == State::Restart {
            watching(client).map(Box::new)
        } else {
            None
        };
        let status = match state {
            State::InventoryFetch => "Refreshing inventory…".into(),
            State::GamesUpdate => "Checking rewards…".into(),
            State::ChannelsFetch | State::ChannelsCleanup | State::ChannelSwitch => {
                "Finding a stream…".into()
            }
            State::Restart => "Selecting a stream…".into(),
            State::Idle if client.wanted_games.is_empty() => {
                "Waiting for an eligible campaign".into()
            }
            State::Idle => "Waiting for eligible streams".into(),
            State::Exit => "Stopping mining…".into(),
        };
        let inventory = (*revision != Some(client.inventory_revision())
            && (inventory == InventoryStatus::Ready || !client.inventory.is_empty()))
        .then(|| {
            *revision = Some(client.inventory_revision());
            Dashboard::from_client(client, Utc::now())
        });
        Self {
            channels: channel_rows(client),
            current,
            status,
            inventory,
            failed,
            refreshing,
        }
    }
}

fn watching(client: &TwitchClient) -> Option<NowMining> {
    let id = (*client.watching_channel.read())?;
    let channel = client.channels.get(&id)?.try_lock().ok()?;
    if !channel.online() {
        return None;
    }
    let progress = client.drop_progress.read();
    let (campaign, drop) = client
        .inventory
        .iter()
        .filter(|c| c.linked && c.base_can_earn(Some(&channel)))
        .flat_map(|campaign| {
            campaign
                .drops()
                .filter(|drop| drop.can_earn(&campaign.timed_drops))
                .map(move |drop| (campaign, drop))
        })
        .min_by_key(|(campaign, drop)| {
            let last = progress
                .get(&drop.base.id)
                .filter(|p| p.channel_id == id)
                .map(|p| p.last_updated);
            (
                std::cmp::Reverse(last),
                campaign.remaining_minutes(),
                drop.remaining_minutes(),
            )
        })?;
    Some(NowMining {
        game: campaign.game.name.clone(),
        channel: channel.name().to_string(),
        campaign_id: campaign.id.clone(),
        reward: Reward::from_drop(drop, campaign.ends_at),
    })
}

#[derive(Default)]
pub enum Miner {
    #[default]
    Stopped,
    Active {
        session: Session,
        current: Option<Box<NowMining>>,
        status: String,
        connected: bool,
    },
    Stopping,
    Failed(&'static str),
}

impl Miner {
    pub fn request_close(&mut self) -> bool {
        self.stop();
        !matches!(self, Self::Stopping)
    }

    pub fn change_mode(
        &self,
        settings: &mut Settings,
        inventory: &crate::inventory::Inventory,
        mode: PriorityMode,
    ) -> Outcome {
        if settings.priority_mode() == mode {
            return Ok(());
        }
        let mut draft = settings.clone();
        draft.set_priority_mode(mode);
        self.save_settings(settings, &mut draft, inventory)?;
        *settings = draft;
        Ok(())
    }

    pub fn requires_rank_validation(&self, current: &Settings, draft: &Settings) -> bool {
        matches!(self, Self::Active { .. })
            && draft.priority_mode() == PriorityMode::PriorityOnly
            && priorities::changed(current, draft)
    }

    pub fn save_settings(
        &self,
        current: &Settings,
        draft: &mut Settings,
        inventory: &crate::inventory::Inventory,
    ) -> Outcome {
        // Recheck at save time in case the inventory changed while editing.
        if self.requires_rank_validation(current, draft) {
            priorities::validate(draft, inventory)?;
        }
        let reselect = priorities::changed(current, draft)
            || current.auto_claim() != draft.auto_claim()
            || current.available_drops_check() != draft.available_drops_check()
            || current.enable_badges_emotes() != draft.enable_badges_emotes()
            || current.proxy() != draft.proxy()
            || current.connection_quality() != draft.connection_quality();
        let permit = match self {
            Self::Active { session, .. } if reselect => Some(
                session
                    .commands
                    .try_reserve()
                    .map_err(|_| "Miner busy. Try saving again.")?,
            ),
            _ => None,
        };
        draft.save(false).map_err(|_| "Could not save settings.")?;
        if let Some(permit) = permit {
            permit.send(Command::Apply(Box::new(draft.clone())));
        }
        Ok(())
    }

    pub fn can_start(&self, inventory: &crate::inventory::Inventory) -> bool {
        matches!(self, Self::Stopped | Self::Failed(_))
            && !inventory.loading
            && inventory.snapshot().is_some()
    }

    pub fn stop(&mut self) {
        if matches!(self, Self::Active { .. }) {
            *self = Self::Stopping;
        }
    }

    pub fn apply(&mut self, inventory: &mut crate::inventory::Inventory, event: Event) {
        match event {
            Event::Changed(update) => {
                let Self::Active {
                    status, current, ..
                } = self
                else {
                    return;
                };
                *current = update.current;
                *status = update.status;
                inventory.update_mining(
                    current.as_deref().map(|live| live.campaign_id.as_str()),
                    update.inventory,
                );
                if update.failed {
                    inventory.finish(Err("Could not refresh the mining inventory."));
                }
                inventory.loading = update.refreshing;
            }
            Event::Claimed(_) | Event::SwitchRejected => {}
            Event::Connection(online) => {
                if let Self::Active { connected, .. } = self {
                    *connected = online;
                }
            }
            Event::Finished(result) => {
                inventory.update_mining(None, None);
                inventory.loading = false;
                *self = match result {
                    Ok(()) => Self::Stopped,
                    Err(message) => Self::Failed(message),
                };
            }
        }
    }
}

#[cfg(test)]
mod tests;
