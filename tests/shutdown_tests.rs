#![cfg(unix)]

use std::{fs, process::Stdio, time::Duration};
use tokio::{net::TcpListener, process::Command, time::timeout};
use twitch_miner::settings::SettingsFile;

#[tokio::test]
async fn cli_interrupts_cancel_a_stalled_sign_in_and_exit_cleanly() -> anyhow::Result<()> {
    for signal in ["-INT", "-TERM"] {
        let home = tempfile::tempdir()?;
        let data = home.path().join("glosser");
        fs::create_dir(&data)?;
        let proxy = TcpListener::bind("127.0.0.1:0").await?;
        let settings = SettingsFile {
            proxy: Some(format!("http://{}", proxy.local_addr()?)),
            ..Default::default()
        };
        fs::write(data.join("settings.json"), serde_json::to_vec(&settings)?)?;
        let mut miner = Command::new(env!("CARGO_BIN_EXE_twitch-miner"))
            .arg("run")
            .env("HOME", home.path())
            .env("XDG_DATA_HOME", home.path())
            .env("XDG_STATE_HOME", home.path())
            .env_remove("TWITCH_AUTH_TOKEN")
            .current_dir(home.path())
            .stdout(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;

        // Hold the first request open. This also synchronizes signal delivery
        // with the client holding its lock during initialization.
        let (_connection, _) = timeout(Duration::from_secs(5), proxy.accept()).await??;
        assert!(Command::new("kill")
            .args([signal, &miner.id().unwrap().to_string()])
            .status()
            .await?
            .success());
        let status = timeout(Duration::from_secs(3), miner.wait()).await??;
        assert!(status.success(), "{signal} exited with {status}");
    }
    Ok(())
}
