use tokio::{runtime::Runtime, task::JoinHandle};

fn listen() -> std::io::Result<(Runtime, JoinHandle<bool>)> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()?;
    let (mut interrupt, mut terminate) = {
        use tokio::signal::unix::{signal, SignalKind};
        let _guard = runtime.enter();
        (
            signal(SignalKind::interrupt())?,
            signal(SignalKind::terminate())?,
        )
    };
    let task = runtime.spawn(async move {
        tokio::select! {
            event = interrupt.recv() => event.is_some(),
            event = terminate.recv() => event.is_some(),
        }
    });
    Ok((runtime, task))
}

pub fn install(cx: &mut gpui::Context<crate::Glosser>) {
    let Ok((runtime, task)) = listen() else {
        eprintln!("Could not listen for terminal interrupts. Quit from the dashboard.");
        return;
    };
    cx.spawn(async move |this, cx| {
        let result = task.await;
        drop(runtime);
        if matches!(result, Ok(true)) {
            let _ = this.update(cx, |this, cx| {
                if this.request_close(cx) {
                    cx.quit();
                }
            });
        } else {
            eprintln!("Terminal interrupt listener stopped. Quit from the dashboard.");
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{process::Command, time::Duration};

    #[test]
    fn terminal_signals_request_shutdown() {
        const CHILD: &str = "GLOSSER_TEST_EXIT_SIGNAL";
        if let Ok(signal) = std::env::var(CHILD) {
            assert!(matches!(signal.as_str(), "-INT" | "-TERM"));
            let (runtime, task) = listen().unwrap();
            assert!(Command::new("/bin/kill")
                .args([signal, std::process::id().to_string()])
                .status()
                .unwrap()
                .success());
            assert!(runtime.block_on(async {
                tokio::time::timeout(Duration::from_secs(2), task)
                    .await
                    .unwrap()
                    .unwrap()
            }));
            return;
        }
        for signal in ["-TERM", "-INT"] {
            let child = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "shutdown::tests::terminal_signals_request_shutdown",
                ])
                .env(CHILD, signal)
                .output()
                .unwrap();
            assert!(
                child.status.success(),
                "{signal} exited with {}",
                child.status
            );
        }
    }
}
