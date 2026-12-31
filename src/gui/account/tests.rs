use super::*;
use serde_json::json;
use twitch_miner::utils::{create_nonce, CHARS_HEX_LOWER};
use wiremock::{
    matchers::{header, method, path},
    Mock, MockServer, ResponseTemplate,
};

#[test]
fn callback_only_accepts_the_corresponding_twitch_login() {
    assert_eq!(
        callback(
            "https://www.twitch.tv/#access_token=test&state=abc&token_type=bearer",
            "abc"
        )
        .unwrap(),
        "test"
    );
    for url in [
        "https://www.twitch.tv/#access_token=test",
        "https://www.twitch.tv/#access_token=test&state=other",
        "https://www.twitch.tv/#state=abc&access_token=",
        "https://www.twitch.tv/#state=abc&access_token=test&access_token=other",
        "https://www.twitch.tv.example.com/#access_token=test&state=abc",
        "http://www.twitch.tv/#access_token=test&state=abc",
        "https://www.twitch.tv/?access_token=test&state=abc",
        "https://www.twitch.tv/#access_token=test%0D%0A&state=abc",
        "test",
    ] {
        assert!(callback(url, "abc").is_err());
    }
}

#[tokio::test]
async fn validation_requires_matching_client_and_valid_user_before_saving() {
    let server = MockServer::start().await;
    let id = client_type::android_app().client_id;
    for (route, body) in [
        ("valid", json!({"user_id":"123","client_id":id})),
        ("wrong", json!({"user_id":"123","client_id":"wrong"})),
        ("missing", json!({"client_id":id})),
    ] {
        Mock::given(method("GET"))
            .and(path(format!("/{route}")))
            .and(header("authorization", "OAuth test"))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .expect(1)
            .mount(&server)
            .await;
        let result = verify(
            &reqwest::Client::new(),
            &format!("{}/{route}", server.uri()),
            "test",
        )
        .await;
        if route == "valid" {
            assert_eq!(result.unwrap(), 123)
        } else {
            assert!(result.is_err())
        }
    }
}

fn storage_path() -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "glosser-{}.json",
        create_nonce(CHARS_HEX_LOWER, 32)
    ))
}

#[test]
fn pasted_return_url_must_match_the_current_unexpired_login() {
    let login = Login::new();
    let url = login.authorize_url();
    assert_eq!(url.origin().ascii_serialization(), "https://id.twitch.tv");
    assert_eq!(url.path(), "/oauth2/authorize");
    let params: std::collections::HashMap<_, _> = url.query_pairs().collect();
    assert_eq!(params["redirect_uri"], "https://www.twitch.tv/");
    assert_eq!(params["state"], login.state);
    let address = format!(
        "https://www.twitch.tv/#access_token=example&state={}",
        login.state
    );
    assert_eq!(login.check(&address).unwrap(), "example");
    assert!(Login::new().check(&address).is_err());
    let expired = Login {
        started: Instant::now() - Duration::from_secs(301),
        ..login
    };
    assert!(expired.check(&address).is_err());
}

#[test]
fn manual_sign_in_links_share_the_pending_request_and_renew_expired_requests() {
    let mut login = Login::new();
    let original = login.authorize_url();
    assert_eq!(login.link_for_copy(), original);
    login.started -= LOGIN_LIMIT;
    let renewed = login.link_for_copy();
    assert_ne!(renewed, original);
    assert_eq!(renewed, login.authorize_url());
    assert!(!renewed.as_str().contains("access_token"));
    let address = format!(
        "https://www.twitch.tv/#access_token=example&state={}",
        login.state
    );
    assert_eq!(login.check(&address).unwrap(), "example");
}

#[test]
fn pasted_denial_must_match_the_current_twitch_login() {
    let login = Login::new();
    let denial = format!(
        "https://www.twitch.tv/?error=access_denied&state={}",
        login.state
    );
    assert_eq!(login.check(&denial), Err(DENIED));
    assert_eq!(
        login.check(&denial.replace("www.twitch.tv", "not-twitch.invalid")),
        Err(INVALID)
    );
    assert_eq!(login.check(&format!("{denial}&state=other")), Err(INVALID));
    assert_eq!(Login::new().check(&denial), Err(INVALID));
}

#[test]
fn in_flight_account_panels_cannot_be_cancelled() {
    assert!(Panel::Failed(VERIFY).cancellable());
    assert!(Panel::Confirm(None).cancellable());
    assert!(Panel::Confirm(Some(VERIFY)).cancellable());
    assert!(!Panel::Verifying.cancellable());
    assert!(!Panel::SigningOut.cancellable());
}

#[test]
fn finder_session_stays_outside_the_bundle_and_survives_relocation() {
    let home = storage_path().with_extension("home");
    for executable in [
        "/Applications/Glosser.app/Contents/MacOS/glosser",
        "/Users/example/Downloads/Renamed.app/Contents/MacOS/glosser",
    ] {
        assert_eq!(
            session_path(Path::new(executable), Some(&home)).unwrap(),
            home.join("Library/Application Support/Glosser/session.enc")
        );
        assert!(session_path(Path::new(executable), None).is_err());
    }
    assert_eq!(
        session_path(Path::new("/tmp/target/release/glosser"), Some(&home)).unwrap(),
        Path::new("./session.enc")
    );
    assert!(!home.exists());
}

#[test]
fn bundled_upgrade_moves_the_saved_session_once_and_respects_sign_out() {
    let home = storage_path().with_extension("home");
    let executable = Path::new("/Applications/Glosser.app/Contents/MacOS/glosser");
    let support = home.join("Library/Application Support");
    let previous = support.join(format!("Twitch {APP_NAME}")).join("cookies");
    let current = support.join("Glosser/session.enc");
    let legacy = support.join("Glosser/cookies");
    std::fs::create_dir_all(previous.parent().unwrap()).unwrap();
    std::fs::write(&previous, b"original").unwrap();
    assert_eq!(session_path(executable, Some(&home)).unwrap(), current);
    assert!(!previous.exists());
    assert_eq!(std::fs::read(&legacy).unwrap(), b"original");

    // The encrypted file, including a signed-out session, is authoritative.
    std::fs::rename(&legacy, &current).unwrap();
    std::fs::write(&previous, b"older-build").unwrap();
    assert_eq!(session_path(executable, Some(&home)).unwrap(), current);
    assert!(!legacy.exists());
    assert!(previous.is_file());
    std::fs::remove_dir_all(home).unwrap();
}

#[cfg(not(target_os = "macos"))]
#[test]
fn desktop_storage_ignores_the_launcher_directory_and_shares_the_cli_session() {
    use std::{env, fs, process::Command};
    use twitch_miner::{core::cache::ImageCache, paths::default_cookies_path};

    const CHILD: &str = "GLOSSER_TEST_STORAGE";
    if let Some(expected) = env::var_os(CHILD) {
        prepare_storage().unwrap();
        let directory = PathBuf::from(expected);
        let cookies = cookies_path().unwrap();
        assert_eq!(cookies, directory.join("session.enc"));
        assert_eq!(default_cookies_path(), Some(cookies.clone()));
        if env::var_os("TWITCH_AUTH_TOKEN").is_some() {
            // Reconnecting with an environment token must leave the saved login intact.
            store(&cookies, Some(("fixture", 123))).unwrap();
            let mut source = Source::detect();
            assert_eq!(source, Source::Environment);
            source.sign_out().unwrap();
            assert_eq!(source, Source::SignedOut);
            assert!(Source::has_environment_token());
            assert_eq!(
                CookieStorage::new(cookies)
                    .get_cookie("auth-token")
                    .as_deref(),
                Some("fixture")
            );
            return;
        }

        assert_eq!(Source::detect(), Source::SignedOut);
        store(&cookies, Some(("fixture", 123))).unwrap();
        let mut source = Source::detect();
        assert_eq!(source, Source::Saved);
        assert!(!Source::has_environment_token());
        source.sign_out().unwrap();
        assert_eq!(Source::detect(), Source::SignedOut);

        let mut settings = Settings::load();
        settings.set_background_mining(true);
        settings.save(false).unwrap();
        assert!(Settings::load().background_mining());
        assert!(directory.join("settings.json").is_file());
        let _cache = ImageCache::default();
        assert!(directory.join("cache").is_dir());
        return;
    }

    let root = tempfile::tempdir().unwrap();
    let launcher = root.path().join("launcher");
    let profile = root.path().join("User données");
    let program = env::current_exe().unwrap();
    let (program, data, key) = if cfg!(windows) {
        let portable = root.path().join("Portable Glösser");
        fs::create_dir_all(&portable).unwrap();
        let exe = portable.join("glosser.exe");
        fs::copy(program, &exe).unwrap();
        (
            exe,
            portable.join("GlosserData"),
            profile.join("Glosser/session.key"),
        )
    } else {
        (
            program,
            profile.join("glosser"),
            profile.join("state/glosser/session.key"),
        )
    };
    fs::create_dir_all(&launcher).unwrap();
    let unrelated = launcher.join("cookies");
    fs::write(&unrelated, b"unrelated").unwrap();
    let mut child = Command::new(program);
    child
        .args([
            "--exact",
            "account::tests::desktop_storage_ignores_the_launcher_directory_and_shares_the_cli_session",
            "--nocapture",
        ])
        .current_dir(&launcher)
        .env_remove("TWITCH_AUTH_TOKEN")
        .env("LOCALAPPDATA", &profile)
        .env("XDG_DATA_HOME", &profile)
        .env("XDG_STATE_HOME", profile.join("state"))
        .env(CHILD, &data);
    let run = |command: &mut Command| {
        let output = command.output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    run(&mut child);
    assert!(data.join("session.enc").is_file());
    assert!(!data.join("session.key").exists());
    assert!(key.is_file());
    run(child.env("TWITCH_AUTH_TOKEN", "environment-fixture"));
    assert_eq!(fs::read(&unrelated).unwrap(), b"unrelated");
    assert_eq!(fs::read_dir(launcher).unwrap().count(), 1);
}
