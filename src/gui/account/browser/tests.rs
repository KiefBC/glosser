use super::*;

#[test]
fn follows_only_the_dedicated_tab_and_main_frame() {
    let login = Login::new();
    let fragment = format!("#access_token=fixture&state={}", login.state);
    let mut tab = Tab {
        session: "session".into(),
        frame: "main".into(),
    };
    let mut event = json!({"sessionId":"elsewhere","method":"Page.frameNavigated","params":{"frame":{
        "id":"main","url":"https://www.twitch.tv/", "urlFragment":fragment
    }}});
    assert!(tab.navigation(&event).unwrap().is_none());
    event["sessionId"] = json!("session");
    event["params"]["frame"]["parentId"] = json!("parent");
    assert!(tab.navigation(&event).unwrap().is_none());
    event["params"]["frame"]
        .as_object_mut()
        .unwrap()
        .remove("parentId");
    let address = tab.navigation(&event).unwrap().unwrap();
    assert_eq!(login.redirect(&address), Some(Ok("fixture".into())));
    let mut within = json!({"sessionId":"session","method":"Page.navigatedWithinDocument",
        "params":{"frameId":"child","url":address}});
    assert!(tab.navigation(&within).unwrap().is_none());
    within["params"]["frameId"] = json!("main");
    assert_eq!(tab.navigation(&within).unwrap().unwrap(), address);
}

#[test]
fn tab_close_is_terminal_even_when_chrome_stays_running() {
    let mut tab = Tab {
        session: "ours".into(),
        frame: "main".into(),
    };
    for (id, closed) in [("other", false), ("ours", true)] {
        let event = json!({"method":"Target.detachedFromTarget","params":{"sessionId":id}});
        assert_eq!(tab.navigation(&event).is_err(), closed);
    }
}

#[test]
fn login_uses_a_regular_window_in_the_temporary_profile() {
    let (parent, child) = UnixStream::pair().unwrap();
    let mut pipe = Pipe::new(parent).unwrap();
    let mut chrome = Pipe::new(child).unwrap();
    let stop = AtomicBool::new(false);
    let deadline = Instant::now() + Duration::from_secs(2);
    thread::scope(|scope| {
        let watcher = scope.spawn(move || pipe.watch("about:blank", &stop, deadline, |_| None));
        let first = chrome.receive(&AtomicBool::new(false), deadline).unwrap();
        drop(chrome);
        assert!(watcher.join().unwrap().is_err());
        assert_eq!(first["method"], "Target.createTarget");
        assert_eq!(first["params"]["url"], "about:blank");
        assert_eq!(first["params"]["newWindow"], true);
        assert!(first["params"].get("browserContextId").is_none());
    });
}

#[test]
fn private_pipe_handles_multiple_messages_and_rejects_truncated_data() {
    let (parent, mut child) = UnixStream::pair().unwrap();
    let mut pipe = Pipe::new(parent).unwrap();
    child
        .write_all(b"{\"id\":1}\0{\"id\":2}\0{\"id\":3}")
        .unwrap();
    drop(child);
    let stop = AtomicBool::new(false);
    let limit = Instant::now() + Duration::from_secs(2);
    assert_eq!(pipe.receive(&stop, limit).unwrap()["id"], 1);
    assert_eq!(pipe.receive(&stop, limit).unwrap()["id"], 2);
    assert!(pipe.receive(&stop, limit).is_err());
}

#[test]
fn cancellation_unblocks_a_silent_browser_and_joins_the_worker() {
    let (parent, _child) = UnixStream::pair().unwrap();
    let mut pipe = Pipe::new(parent).unwrap();
    let (ready, started) = std::sync::mpsc::channel();
    let (worker, mut result) = Worker::spawn(move |stop| {
        ready.send(()).unwrap();
        pipe.receive(stop, Instant::now() + Duration::from_secs(5))
            .map(|_| String::new())
    })
    .unwrap();
    started.recv_timeout(Duration::from_secs(2)).unwrap();
    let start = Instant::now();
    drop(worker);
    assert!(start.elapsed() < Duration::from_secs(2));
    assert!(result.try_recv().unwrap().is_err());
}

#[test]
fn a_worker_panic_returns_a_safe_failure() {
    let (worker, mut result) = Worker::spawn(|_| panic!("test panic")).unwrap();
    drop(worker);
    assert_eq!(result.try_recv().unwrap(), Err(UNAVAILABLE));
}

#[test]
fn expired_deadline_does_not_wait_for_browser_messages() {
    let (parent, _child) = UnixStream::pair().unwrap();
    let mut pipe = Pipe::new(parent).unwrap();
    assert_eq!(
        pipe.receive(&AtomicBool::new(false), Instant::now()),
        Err(EXPIRED)
    );
}

#[test]
#[ignore = "opens an isolated Chromium window with an offline test page"]
fn chromium_reports_redirects_and_removes_its_profile() {
    use std::os::unix::fs::PermissionsExt;
    let mut browser = Browser::launch(&executable().unwrap()).unwrap();
    let profile = browser._profile.path().to_owned();
    assert_eq!(profile.metadata().unwrap().permissions().mode() & 0o077, 0);
    let file = profile.join("test.html");
    std::fs::write(
        &file,
        "<title>Glosser login test</title><script>location.hash='complete'</script>",
    )
    .unwrap();
    let mut page = url::Url::from_file_path(&file).unwrap();
    page.set_fragment(Some("initial"));
    let initial = std::cell::Cell::new(false);
    let result = browser.pipe.watch(
        page.as_str(),
        &AtomicBool::new(false),
        Instant::now() + Duration::from_secs(12),
        |url| {
            if url.ends_with("#initial") {
                initial.set(true);
            }
            url.ends_with("#complete").then(|| Ok("done".into()))
        },
    );
    browser
        .pipe
        .send(json!({"id":90,"method":"Target.getBrowserContexts"}))
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    let contexts = loop {
        let message = browser
            .pipe
            .receive(&AtomicBool::new(false), deadline)
            .unwrap();
        if message["id"] == 90 {
            break message["result"]["browserContextIds"]
                .as_array()
                .unwrap()
                .len();
        }
    };
    drop(browser);
    assert!(!profile.exists());
    assert_eq!(
        contexts, 0,
        "login opened an additional private browser context"
    );
    assert_eq!(result, Ok("done".into()));
    assert!(initial.get());
}
