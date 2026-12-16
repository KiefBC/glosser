use crate::model::{self, Dashboard};
use chrono::Utc;
use std::{sync::Arc, time::Duration};
use tokio::{
    runtime::Builder,
    sync::{mpsc, oneshot, watch, Mutex},
    time::timeout,
};
use twitch_miner::{
    constants::State,
    core::twitch::{InventoryStatus, TwitchClient},
    settings::Settings,
};

type Client = Arc<Mutex<TwitchClient>>;
type Outcome = Result<(), &'static str>;

pub struct Session {
    reload: mpsc::Sender<()>,
    _stop: oneshot::Sender<()>,
}

pub struct Update {
    pub status: String,
    pub inventory: Option<Dashboard>,
    pub failed: bool,
    pub refreshing: bool,
}

pub enum Event {
    Changed(Update),
    Connection(bool),
    Finished(Outcome),
}

pub fn target<'a>(
    settings: &Settings,
    inventory: &'a crate::inventory::Inventory,
) -> Result<Option<&'a str>, &'static str> {
    if settings.priority_mode() != twitch_miner::constants::PriorityMode::PriorityOnly
        || !settings.priority().is_empty()
    {
        return Ok(None);
    }
    let campaign = inventory
        .visible()
        .find(|c| inventory.is_selected(c))
        .ok_or("Select a campaign to choose a game")?;
    if settings.exclude().contains(&campaign.game) {
        return Err("This game is excluded in settings");
    }
    if campaign.status == "Expired" || campaign.game.trim().is_empty() {
        return Err("Select an active or upcoming campaign");
    }
    Ok(Some(&campaign.game))
}

pub fn session_settings(
    mut settings: Settings,
    inventory: &crate::inventory::Inventory,
) -> Result<Settings, &'static str> {
    if let Some(game) = target(&settings, inventory)? {
        settings.set_priority(vec![game.to_owned()]);
    }
    Ok(settings)
}

impl Session {
    pub fn start(settings: Settings) -> Result<(Self, mpsc::Receiver<Event>), &'static str> {
        let (reload, commands) = mpsc::channel(1);
        let (stop, cancel) = oneshot::channel();
        let (events, receive) = mpsc::channel(4);
        std::thread::Builder::new()
            .name("twitch-miner".into())
            .spawn(move || {
                let outcome = match Builder::new_current_thread().enable_all().build() {
                    Ok(runtime) => {
                        let result = runtime.block_on(run(settings, commands, cancel, &events));
                        runtime.shutdown_timeout(Duration::from_secs(1));
                        result
                    }
                    Err(_) => Err("Could not start the mining runtime."),
                };
                let _ = events.blocking_send(Event::Finished(outcome));
            })
            .map_err(|_| "Could not start the mining worker.")?;
        Ok((
            Self {
                reload,
                _stop: stop,
            },
            receive,
        ))
    }

    pub fn refresh(&self) -> bool {
        self.reload.try_send(()).is_ok()
    }
}

async fn run(
    settings: Settings,
    commands: mpsc::Receiver<()>,
    mut cancel: oneshot::Receiver<()>,
    events: &mpsc::Sender<Event>,
) -> Outcome {
    let mut client = TwitchClient::new("./cookies".into(), settings);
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
    commands: mpsc::Receiver<()>,
    cancel: oneshot::Receiver<()>,
    changes: watch::Receiver<InventoryStatus>,
    events: &mpsc::Sender<Event>,
) -> Outcome {
    let run = TwitchClient::run(twitch);
    tokio::pin!(run);
    tokio::select! {
        biased;
        _ = cancel => {},
        result = &mut run => return result.map_err(|_| "Mining stopped. Check Twitch connectivity and try again."),
        _ = observe(twitch, commands, changes, events) => {},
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
        client.inventory.clear();
        client.campaigns.clear();
        client.drops.clear();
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
    mut commands: mpsc::Receiver<()>,
    mut changes: watch::Receiver<InventoryStatus>,
    events: &mpsc::Sender<Event>,
) {
    let mut revision = None;
    let mut socket: Option<watch::Receiver<bool>> = None;
    loop {
        tokio::select! {
            command = commands.recv() => {
                if command.is_none() {
                    return;
                }
                twitch.lock().await.change_state(State::InventoryFetch);
            }
            changed = changes.changed() => {
                if changed.is_err() {
                    return;
                }
                let (pool, update) = {
                    let client = twitch.lock().await;
                    let status = *changes.borrow_and_update();
                    (client.websocket.clone(), Update::snapshot(&client, status, &mut revision))
                };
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
        let status = match state {
            State::InventoryFetch => "Refreshing inventory…".into(),
            State::GamesUpdate => "Checking rewards…".into(),
            State::ChannelsFetch | State::ChannelsCleanup | State::ChannelSwitch => {
                "Finding a stream…".into()
            }
            State::Restart => watching(client).unwrap_or_else(|| "Selecting a stream…".into()),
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
            Dashboard::from_inventory(&client.inventory, Utc::now())
        });
        Self {
            status,
            inventory,
            failed,
            refreshing,
        }
    }
}

fn watching(client: &TwitchClient) -> Option<String> {
    let id = (*client.watching_channel.read())?;
    let channel = client.channels.get(&id)?.try_lock().ok()?;
    let mut title = format!("Watching {}", channel.name());
    if let Some(game) = channel.game() {
        title.push_str(&format!(" · {}", game.name));
    }
    if let Some(drop) = client
        .inventory
        .iter()
        .filter(|c| c.can_earn(Some(&channel)))
        .min_by_key(|c| c.remaining_minutes())
        .and_then(|c| c.first_drop())
    {
        let estimate = if drop.extra_current_minutes > 0 {
            "~"
        } else {
            ""
        };
        title.push_str(&format!(
            " · {estimate}{} / {} min",
            drop.current_minutes(),
            drop.required_minutes
        ));
    }
    Some(title)
}

#[derive(Default)]
pub enum Miner {
    #[default]
    Stopped,
    Active {
        session: Session,
        status: String,
        connected: bool,
    },
    Stopping,
    Failed(&'static str),
}

impl Miner {
    pub fn can_start(&self, inventory: &crate::inventory::Inventory) -> bool {
        matches!(self, Self::Stopped | Self::Failed(_))
            && !inventory.loading
            && inventory.snapshot.is_some()
    }

    pub fn stop(&mut self) {
        if matches!(self, Self::Active { .. }) {
            *self = Self::Stopping;
        }
    }

    pub fn apply(&mut self, inventory: &mut crate::inventory::Inventory, event: Event) {
        match event {
            Event::Changed(update) => {
                let Self::Active { status, .. } = self else {
                    return;
                };
                *status = update.status;
                if let Some(snapshot) = update.inventory {
                    inventory.finish(Ok(snapshot));
                }
                if update.failed {
                    inventory.finish(Err("Could not refresh the mining inventory."));
                }
                inventory.loading = update.refreshing;
            }
            Event::Connection(online) => {
                if let Self::Active { connected, .. } = self {
                    *connected = online;
                }
            }
            Event::Finished(result) => {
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
