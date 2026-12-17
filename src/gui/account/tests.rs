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
fn dedicated_and_manual_login_use_one_time_authorization_requests() {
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
fn only_a_matching_twitch_denial_ends_the_login() {
    let login = Login::new();
    for prefix in ["https://www.twitch.tv/", "https://not-twitch.invalid/"] {
        let denial = format!("{prefix}?error=access_denied&state={}", login.state);
        assert_eq!(
            login.redirect(&denial),
            (prefix == "https://www.twitch.tv/").then_some(Err(DENIED))
        );
    }
    assert!(login
        .redirect("https://www.twitch.tv/?error=access_denied&state=other")
        .is_none());
    assert!(login
        .redirect("https://www.twitch.tv/#access_token=test&state=wrong")
        .is_none());
    assert!(login.redirect("https://www.twitch.tv/login").is_none());
    let valid = format!(
        "https://www.twitch.tv/#access_token=test&state={}",
        login.state
    );
    assert_eq!(login.redirect(&valid), Some(Ok("test".into())));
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
