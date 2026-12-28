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
fn sign_out_removes_all_saved_sessions_preserving_unrelated_cookies() {
    let path = storage_path();
    let storage = CookieStorage::new(path.clone());
    storage
        .save_cookie("auth-token", "old", "twitch.tv")
        .unwrap();
    storage
        .save_cookie("unique_id", "fixture", "www.twitch.tv")
        .unwrap();
    store(&path, Some(("fresh", 123))).unwrap();
    assert_eq!(storage.get_cookie("auth-token").as_deref(), Some("fresh"));
    assert_eq!(storage.get_cookie("persistent").as_deref(), Some("123"));
    store(&path, None).unwrap();
    assert!(storage.get_cookie("auth-token").is_none());
    assert!(storage.get_cookie("persistent").is_none());
    assert_eq!(storage.get_cookie("unique_id").as_deref(), Some("fixture"));
    std::fs::remove_file(path).unwrap();
}

#[cfg(unix)]
#[test]
fn rewritten_session_files_are_private() {
    use std::os::unix::fs::PermissionsExt;
    let path = storage_path();
    std::fs::write(&path, "{}").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    CookieStorage::new(path.clone())
        .save_cookie("auth-token", "test", "www.twitch.tv")
        .unwrap();
    let permissions = std::fs::metadata(&path).unwrap().permissions().mode();
    std::fs::remove_file(path).unwrap();
    assert_eq!(permissions & 0o077, 0);
}

#[test]
fn unreadable_cookie_data_is_never_overwritten() {
    let path = storage_path();
    std::fs::write(&path, "broken").unwrap();
    let result = store(&path, Some(("fresh", 123)));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "broken");
    std::fs::remove_file(path).unwrap();
    assert!(result.is_err());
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
fn primary_sign_in_and_retry_use_the_default_browser_without_an_environment_token() {
    for detected in [Source::SignedOut, Source::Saved] {
        assert_eq!(LoginRoute::primary(detected), LoginRoute::DefaultBrowser);
    }
    assert_eq!(
        LoginRoute::primary(Source::Environment),
        LoginRoute::Environment
    );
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
            home.join("Library/Application Support/Glosser/cookies")
        );
        assert!(session_path(Path::new(executable), None).is_err());
    }
    assert_eq!(
        session_path(Path::new("/tmp/target/release/glosser"), Some(&home)).unwrap(),
        Path::new("./cookies")
    );
    assert!(!home.exists());
}

#[test]
fn bundled_upgrade_moves_the_saved_session_once_and_respects_sign_out() {
    let home = storage_path().with_extension("home");
    let executable = Path::new("/Applications/Glosser.app/Contents/MacOS/glosser");
    let support = home.join("Library/Application Support");
    let previous = support.join(format!("Twitch {APP_NAME}")).join("cookies");
    let current = support.join("Glosser/cookies");
    store(&previous, Some(("before", 123))).unwrap();

    assert_eq!(session_path(executable, Some(&home)).unwrap(), current);
    assert!(!previous.exists());
    let storage = CookieStorage::new(current.clone());
    assert_eq!(storage.get_cookie("auth-token").as_deref(), Some("before"));

    // An older app can still write its own session after the upgrade.
    store(&previous, Some(("older-build", 456))).unwrap();
    store(&current, None).unwrap();
    assert_eq!(session_path(executable, Some(&home)).unwrap(), current);
    assert!(storage.get_cookie("auth-token").is_none());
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
        let directory = PathBuf::from(expected);
        let cookies = cookies_path().unwrap();
        assert_eq!(cookies, directory.join("cookies"));
        assert_eq!(default_cookies_path(), Some(cookies.clone()));
        assert!(Source::detect() == Source::SignedOut);
        store(&cookies, Some(("fixture", 123))).unwrap();
        let mut source = Source::detect();
        assert!(source == Source::Saved);
        source.sign_out().unwrap();
        assert!(Source::detect() == Source::SignedOut);

        let mut settings = Settings::load();
        settings.set_background_mining(true);
        settings.save(false).unwrap();
        assert!(Settings::load().background_mining());
        assert!(directory.join("settings.json").is_file());
        let _cache = ImageCache::default();
        assert!(directory.join("cache").is_dir());
        return;
    }

    let root = storage_path().with_extension("dir");
    let launcher = root.join("launcher");
    let data = root.join("User données");
    let (variable, subdir) = if cfg!(windows) {
        ("LOCALAPPDATA", "Glosser")
    } else {
        ("XDG_DATA_HOME", "twitch-miner")
    };
    let unrelated = launcher.join("cookies");
    store(&unrelated, Some(("unrelated", 456))).unwrap();
    let child = Command::new(env::current_exe().unwrap())
        .args([
            "--exact",
            "account::tests::desktop_storage_ignores_the_launcher_directory_and_shares_the_cli_session",
            "--nocapture",
        ])
        .current_dir(&launcher)
        .env_remove("TWITCH_AUTH_TOKEN")
        .env(variable, &data)
        .env(CHILD, data.join(subdir))
        .output()
        .unwrap();
    assert!(
        child.status.success(),
        "{}",
        String::from_utf8_lossy(&child.stderr)
    );
    assert!(data.join(subdir).join("cookies").is_file());
    assert_eq!(
        CookieStorage::new(unrelated)
            .get_cookie("auth-token")
            .as_deref(),
        Some("unrelated")
    );
    assert_eq!(fs::read_dir(launcher).unwrap().count(), 1);
    fs::remove_dir_all(root).unwrap();
}
