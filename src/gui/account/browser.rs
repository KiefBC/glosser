use super::{Login, Result, EXPIRED, LOGIN_LIMIT};
use command_fds::{CommandFdExt, FdMapping};
use serde_json::{json, Value};
use std::{
    fs::Permissions,
    io::{BufRead, BufReader, ErrorKind, Write},
    os::unix::{fs::PermissionsExt, net::UnixStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

const UNAVAILABLE: &str =
    "Could not start a dedicated sign-in window. Try again or use your default browser.";
const CLOSED: &str = "The sign-in window closed before Twitch authorized the app.";
const TICK: Duration = Duration::from_millis(100);

pub(crate) struct Worker {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl Worker {
    pub(super) fn start() -> Result<(Self, oneshot::Receiver<Result<String>>)> {
        Self::spawn(|stop| {
            let login = Login::new();
            let mut browser = Browser::launch(&executable().ok_or(UNAVAILABLE)?)?;
            browser.pipe.watch(
                login.authorize_url().as_str(),
                stop,
                login.started + LOGIN_LIMIT,
                |url| login.redirect(url),
            )
        })
    }

    fn spawn(
        run: impl FnOnce(&AtomicBool) -> Result<String> + Send + std::panic::UnwindSafe + 'static,
    ) -> Result<(Self, oneshot::Receiver<Result<String>>)> {
        let stop = Arc::new(AtomicBool::new(false));
        let cancel = Arc::clone(&stop);
        let (send, receive) = oneshot::channel();
        let handle = thread::Builder::new()
            .name("twitch-login".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(|| run(&cancel)).unwrap_or(Err(UNAVAILABLE));
                let _ = send.send(result);
            })
            .map_err(|_| UNAVAILABLE)?;
        Ok((
            Self {
                stop,
                handle: Some(handle),
            },
            receive,
        ))
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn executable() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    let paths = [
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/Applications/Chromium.app/Contents/MacOS/Chromium",
        "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
        "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
        "/Applications/Vivaldi.app/Contents/MacOS/Vivaldi",
    ];
    #[cfg(target_os = "linux")]
    let paths = [
        "/usr/bin/google-chrome-stable",
        "/usr/bin/google-chrome",
        "/usr/bin/chromium",
        "/usr/bin/chromium-browser",
        "/usr/bin/brave-browser",
        "/usr/bin/microsoft-edge",
    ];
    paths
        .into_iter()
        .map(PathBuf::from)
        .find(|path| path.is_file())
}

struct Browser {
    child: Child,
    pipe: Pipe,
    _profile: tempfile::TempDir,
}

impl Browser {
    fn launch(executable: &Path) -> Result<Self> {
        let profile = tempfile::Builder::new()
            .prefix("glosser-login-")
            .permissions(Permissions::from_mode(0o700))
            .tempdir()
            .map_err(|_| UNAVAILABLE)?;
        let (parent, child) = UnixStream::pair().map_err(|_| UNAVAILABLE)?;
        let pipe = Pipe::new(parent)?;
        let mut command = Command::new(executable);
        command
            .fd_mappings(vec![
                FdMapping {
                    parent_fd: child.try_clone().map_err(|_| UNAVAILABLE)?.into(),
                    child_fd: 3,
                },
                FdMapping {
                    parent_fd: child.into(),
                    child_fd: 4,
                },
            ])
            .map_err(|_| UNAVAILABLE)?;
        let mut profile_arg = std::ffi::OsString::from("--user-data-dir=");
        profile_arg.push(profile.path());
        let child = command
            .arg(profile_arg)
            .args([
                "--remote-debugging-pipe",
                "--no-startup-window",
                "--no-first-run",
                "--no-default-browser-check",
                "--disable-extensions",
                "--disable-background-networking",
            ])
            .env_remove("TWITCH_AUTH_TOKEN")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| UNAVAILABLE)?;
        Ok(Self {
            child,
            pipe,
            _profile: profile,
        })
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        let _ = self.pipe.send(json!({"id":99,"method":"Browser.close"}));
        for _ in 0..10 {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Pipe(BufReader<UnixStream>);

impl Pipe {
    fn new(stream: UnixStream) -> Result<Self> {
        stream
            .set_read_timeout(Some(TICK))
            .map_err(|_| UNAVAILABLE)?;
        stream
            .set_write_timeout(Some(TICK))
            .map_err(|_| UNAVAILABLE)?;
        Ok(Self(BufReader::new(stream)))
    }

    fn send(&mut self, message: Value) -> Result<()> {
        let mut bytes = serde_json::to_vec(&message).map_err(|_| UNAVAILABLE)?;
        bytes.push(0);
        self.0.get_mut().write_all(&bytes).map_err(|_| CLOSED)
    }

    fn receive(&mut self, stop: &AtomicBool, deadline: Instant) -> Result<Value> {
        let mut bytes = Vec::new();
        loop {
            if stop.load(Ordering::Acquire) {
                return Err(CLOSED);
            }
            if Instant::now() >= deadline {
                return Err(EXPIRED);
            }
            let buf = match self.0.fill_buf() {
                Ok([]) => return Err(CLOSED),
                Ok(buf) => buf,
                Err(error)
                    if matches!(
                        error.kind(),
                        ErrorKind::Interrupted | ErrorKind::TimedOut | ErrorKind::WouldBlock
                    ) =>
                {
                    continue
                }
                Err(_) => return Err(CLOSED),
            };
            let end = buf.iter().position(|&b| b == 0);
            let len = end.unwrap_or(buf.len());
            if bytes.len() + len > 1024 * 1024 {
                return Err(UNAVAILABLE);
            }
            bytes.extend_from_slice(&buf[..len]);
            self.0.consume(len + usize::from(end.is_some()));
            if end.is_some() {
                return serde_json::from_slice(&bytes).map_err(|_| UNAVAILABLE);
            }
        }
    }

    fn watch(
        &mut self,
        url: &str,
        stop: &AtomicBool,
        deadline: Instant,
        visit: impl Fn(&str) -> Option<Result<String>>,
    ) -> Result<String> {
        let startup = Instant::now() + Duration::from_secs(15);
        let mut request = |message: Value| {
            let id = message["id"].clone();
            self.send(message)?;
            loop {
                let event = self.receive(stop, startup).map_err(|_| UNAVAILABLE)?;
                if event["id"] == id {
                    return event.get("result").cloned().ok_or(UNAVAILABLE);
                }
            }
        };
        let context = request(json!({"id":1,"method":"Target.createBrowserContext"}))?;
        let context = context["browserContextId"].as_str().ok_or(UNAVAILABLE)?;
        let page = request(
            json!({"id":2,"method":"Target.createTarget","params":{"url":"about:blank","newWindow":true,"browserContextId":context}}),
        )?;
        let target = page["targetId"].as_str().ok_or(UNAVAILABLE)?;
        let attached = request(
            json!({"id":3,"method":"Target.attachToTarget","params":{"targetId":target,"flatten":true}}),
        )?;
        let session = attached["sessionId"].as_str().ok_or(UNAVAILABLE)?;
        request(json!({"id":4,"sessionId":session,"method":"Page.enable"}))?;
        let tree = request(json!({"id":5,"sessionId":session,"method":"Page.getFrameTree"}))?;
        let frame = tree["frameTree"]["frame"]["id"]
            .as_str()
            .ok_or(UNAVAILABLE)?;
        let mut tab = Tab {
            session: session.into(),
            frame: frame.into(),
        };
        self.send(
            json!({"id":6,"sessionId":session,"method":"Page.navigate","params":{"url":url}}),
        )?;
        loop {
            let event = self.receive(stop, deadline)?;
            if event["id"] == 6
                && (event.get("error").is_some() || event["result"]["errorText"].is_string())
            {
                return Err("Could not load the sign-in page. Check your connection or use your default browser.");
            }
            if let Some(address) = tab.navigation(&event)? {
                if let Some(result) = visit(&address) {
                    return result;
                }
            }
        }
    }
}

struct Tab {
    session: String,
    frame: String,
}

impl Tab {
    fn navigation(&mut self, event: &Value) -> Result<Option<String>> {
        let params = &event["params"];
        let method = event["method"].as_str();
        if method == Some("Target.detachedFromTarget") && params["sessionId"] == self.session {
            return Err(CLOSED);
        }
        if event["sessionId"] != self.session {
            return Ok(None);
        }
        match method {
            Some("Page.frameNavigated") if params["frame"].get("parentId").is_none() => {
                let frame = &params["frame"];
                self.frame = frame["id"].as_str().ok_or(UNAVAILABLE)?.into();
                let mut address = frame["url"].as_str().ok_or(UNAVAILABLE)?.to_owned();
                if let Some(fragment) = frame["urlFragment"].as_str() {
                    address.push_str(fragment);
                }
                Ok(Some(address))
            }
            Some("Page.navigatedWithinDocument") if params["frameId"] == self.frame => {
                Ok(params["url"].as_str().map(String::from))
            }
            Some("Inspector.detached" | "Inspector.targetCrashed") => Err(CLOSED),
            _ => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests;
