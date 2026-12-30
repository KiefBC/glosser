use std::path::PathBuf;
use std::sync::Arc;
use anyhow::Result;
use clap::{Parser, Subcommand};
use twitch_miner::{constants, core, settings};
use twitch_miner::constants::client_type;
use tracing::{error, info, Level};
use tracing_subscriber::FmtSubscriber;

#[derive(Parser)]
#[command(name = "twitch-miner")]
#[command(about = "Glosser CLI")]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,

    #[arg(short, long, global = true)]
    debug: bool,

    /// Override the saved session file.
    #[arg(long)]
    cookies: Option<PathBuf>,
}

#[derive(Subcommand)]
enum Commands {
    Status,
    Auth,
    Inventory,
    Channels {
        #[arg(short, long, default_value = "10")]
        limit: usize,
    },
    Run,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();

    let log_level = if cli.debug { Level::DEBUG } else { Level::INFO };
    let subscriber = FmtSubscriber::builder()
        .with_max_level(log_level)
        .with_target(false)
        .finish();
    tracing::subscriber::set_global_default(subscriber).expect("Failed to set tracing subscriber");

    #[cfg(not(windows))]
    twitch_miner::paths::migrate_data_dir()?;

    let cookies = || {
        if let Some(path) = cli.cookies {
            return Ok::<_, anyhow::Error>(path);
        }
        let path = twitch_miner::paths::default_cookies_path()
            .ok_or_else(|| anyhow::anyhow!("Could not locate your user data directory. Use --cookies."))?;
        twitch_miner::paths::prepare_storage(&path)?;
        Ok(path)
    };
    match cli.command {
        Some(Commands::Status) => cmd_status(),
        Some(Commands::Auth) => cmd_auth(cookies()?).await,
        Some(Commands::Inventory) => cmd_inventory(cookies()?).await,
        Some(Commands::Channels { limit }) => cmd_channels(cookies()?, limit).await,
        _ => cmd_run(cookies()?).await,
    }
}

fn cmd_status() -> Result<()> {
    println!("Glosser - Status");
    println!("================");
    println!();
    println!("Constants:");
    println!("  MAX_CHANNELS: {}", constants::MAX_CHANNELS);
    println!("  MAX_WEBSOCKETS: {}", constants::MAX_WEBSOCKETS);
    println!("  WATCH_INTERVAL_SECONDS: {}", constants::WATCH_INTERVAL_SECONDS);
    println!();

    let web = client_type::web();
    println!("Web Client:");
    println!("  Client ID: {}", web.client_id);
    println!("  Client URL: {}", web.client_url);
    println!();

    println!("Settings:");
    let settings = settings::Settings::load();
    println!("  Priority Mode: {:?}", settings.priority_mode());
    println!("  Excluded Channels: {:?}", settings.exclude());
    println!("  Priority Channels: {:?}", settings.priority());
    println!();
    println!("State machine: InventoryFetch -> GamesUpdate -> ChannelsCleanup -> ChannelsFetch -> ChannelSwitch -> Restart (loop)");

    Ok(())
}

async fn make_client(cookies_path: PathBuf) -> Result<Arc<tokio::sync::Mutex<core::twitch::TwitchClient>>> {
    let settings = settings::Settings::load();
    let twitch = core::twitch::TwitchClient::new(cookies_path, settings);
    let twitch = Arc::new(tokio::sync::Mutex::new(twitch));
    {
        let lock = twitch.lock().await;
        lock.set_self_arc(Arc::clone(&twitch)).await;
        let mut ws_pool = lock.websocket.lock().await;
        ws_pool.set_twitch_client(Arc::clone(&twitch));
        // Start the periodic reset so the GQL rate limiter's cumulative
        // counter clears each window; otherwise it deadlocks after capacity.
        lock.gql_limiter.clone().spawn_reset_task();
    }
    Ok(twitch)
}

async fn cmd_auth(cookies_path: PathBuf) -> Result<()> {
    println!("Testing authentication...");
    println!();

    let twitch = make_client(cookies_path).await?;
    let mut lock = twitch.lock().await;

    match lock.get_auth().await {
        Ok(auth) => {
            if auth.is_logged_in() {
                println!("Authenticated");
                println!("  User ID: {}", auth.user_id.unwrap_or(0));
                println!("  Device ID: {}", auth.device_id.as_deref().unwrap_or("unknown"));
                println!("  Access token: {}", if auth.access_token.is_some() { "present" } else { "missing" });
            } else {
                println!("Not authenticated");
                println!("  Run with no subcommand to trigger browser login");
            }
        }
        Err(e) => {
            println!("Authentication error: {}", e);
        }
    }

    Ok(())
}

async fn cmd_inventory(cookies_path: PathBuf) -> Result<()> {
    println!("Fetching inventory...");
    println!();

    let twitch = make_client(cookies_path).await?;
    let mut lock = twitch.lock().await;

    // authenticate first so gql requests carry the Authorization header
    if let Err(e) = lock.get_auth().await {
        println!("Authentication failed: {}", e);
        return Ok(());
    }

    drop(lock);
    match core::twitch::TwitchClient::refresh_inventory(&twitch).await {
        Ok(()) => {
            let lock = twitch.lock().await;
            println!("Inventory fetched");
            println!("  Campaigns: {}", lock.inventory.len());
            println!();

            for campaign in &lock.inventory {
                let name = &campaign.name;
                let game = &campaign.game.name;
                println!("  - {} ({})", name, game);
            }
        }
        Err(e) => {
            println!("Failed to fetch inventory: {}", e);
        }
    }

    Ok(())
}

async fn cmd_channels(cookies_path: PathBuf, limit: usize) -> Result<()> {
    println!("Fetching channels...");
    println!();

    let twitch = make_client(cookies_path).await?;
    let mut lock = twitch.lock().await;

    // authenticate first so gql requests carry the Authorization header
    if let Err(e) = lock.get_auth().await {
        println!("Authentication failed: {}", e);
        return Ok(());
    }

    drop(lock);
    if let Err(e) = core::twitch::TwitchClient::refresh_inventory(&twitch).await {
        println!("Failed to fetch inventory: {}", e);
        return Ok(());
    }

    let mut lock = twitch.lock().await;
    let campaign_count = lock.inventory.len();
    println!("  Inventory: {} campaigns", campaign_count);

    let inventory = lock.inventory.clone();
    match lock.fetch_acl_channels(&inventory).await {
        Ok(channels) => {
            println!("  ACL channels: {}", channels.len());
            println!();

            let mut sorted: Vec<String> = channels
                .iter()
                .filter_map(|v| {
                    v.get("name")
                        .and_then(|s| s.as_str())
                        .map(|s| s.to_string())
                })
                .collect();
            sorted.sort();

            println!("Top {} channels:", limit.min(sorted.len()));
            for (i, channel) in sorted.iter().take(limit).enumerate() {
                println!("  {}. {}", i + 1, channel);
            }
        }
        Err(e) => {
            println!("Failed to fetch channels: {}", e);
        }
    }

    Ok(())
}

async fn cmd_run(cookies_path: PathBuf) -> Result<()> {
    info!("Starting Glosser");

    let signal = twitch_miner::utils::shutdown_signal()?;
    let stop = async {
        if !signal.await {
            error!("Terminal interrupt listener stopped. Stopping mining.");
        }
    };
    let twitch = make_client(cookies_path).await?;

    info!("Starting TwitchClient run loop...");
    if let Err(e) = core::twitch::TwitchClient::run_until(&twitch, stop).await {
        error!("TwitchClient run error: {}", e);
    }

    Ok(())
}
