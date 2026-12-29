use super::*;
use tempfile::TempDir;

const TOKEN: &str = "fixture-access-token";
const DOMAIN: &str = "www.twitch.tv";

fn storage() -> (TempDir, CookieStorage) {
    let root = tempfile::tempdir().unwrap();
    let session = CookieStorage::with_key_path(
        root.path().join("portable/session.enc"),
        root.path().join("profile/session.key"),
    );
    (root, session)
}

fn assert_protected(path: &Path) -> Vec<u8> {
    let data = fs::read(path).unwrap();
    assert!(encryption::encrypted(&data));
    for secret in [TOKEN, "auth-token", DOMAIN] {
        assert!(!data
            .windows(secret.len())
            .any(|part| part == secret.as_bytes()));
    }
    data
}

#[test]
fn encrypted_session_reopens_and_uses_fresh_randomness_on_every_save() -> Result<()> {
    let (_root, session) = storage();
    session.replace_login(Some((TOKEN, 123)))?;
    let original = assert_protected(&session.path);
    let key = session.key_path()?;
    assert_eq!(fs::metadata(key)?.len(), 32);
    assert!(!session.path.with_file_name("session.key").exists());
    let reopened = CookieStorage::with_key_path(session.path.clone(), key.to_owned());
    assert_eq!(reopened.get_cookie("auth-token").as_deref(), Some(TOKEN));
    assert_eq!(reopened.get_cookie("persistent").as_deref(), Some("123"));

    let store = Arc::new(TrackingCookieStore::new());
    assert_eq!(reopened.load_into_tracking_store(&store)?, 2);
    reopened.save_cookies(&store.get_cookies())?;
    assert!(original != assert_protected(&session.path));
    let jar = Arc::new(Jar::default());
    session.load_into_jar(&jar)?;
    let url = "https://www.twitch.tv/".parse()?;
    assert!(jar.cookies(&url).unwrap().to_str()?.contains(TOKEN));
    Ok(())
}

#[test]
fn sign_out_forgets_all_twitch_identities_and_preserves_other_cookies() -> Result<()> {
    let (_root, session) = storage();
    session.save_cookie("auth-token", "old", "twitch.tv")?;
    session.save_cookie("persistent", "old", "twitch.tv")?;
    session.save_cookie("unique_id", "fixture", DOMAIN)?;
    session.replace_login(Some((TOKEN, 123)))?;
    assert_eq!(session.get_cookie("auth-token").as_deref(), Some(TOKEN));
    session.replace_login(None)?;
    assert!(session.get_cookie("auth-token").is_none());
    assert!(session.get_cookie("persistent").is_none());
    assert_eq!(session.get_cookie("unique_id").as_deref(), Some("fixture"));
    assert_protected(&session.path);
    Ok(())
}

#[test]
fn copied_folder_requires_fresh_sign_in_only_on_a_different_profile() -> Result<()> {
    let (root, original) = storage();
    original.replace_login(Some((TOKEN, 123)))?;
    let copy = root.path().join("copy.enc");
    fs::copy(&original.path, &copy)?;
    let relocated = CookieStorage::with_key_path(copy.clone(), original.key_path()?.into());
    assert_eq!(relocated.get_cookie("auth-token").as_deref(), Some(TOKEN));

    let other = CookieStorage::with_key_path(copy, root.path().join("other/session.key"));
    assert!(other.get_cookie("auth-token").is_none());
    other.save_from_tracking_store(&TrackingCookieStore::new())?;
    assert!(!other.key_path()?.exists());
    // An existing, different local key also cannot open the copy.
    let existing =
        CookieStorage::with_key_path(root.path().join("other.enc"), other.key_path()?.into());
    existing.replace_login(Some(("other", 15)))?;
    assert!(other.load_cookies().is_err());
    assert!(fs::read(&other.path)? == fs::read(&original.path)?);
    other.replace_login(Some(("new", 456)))?;
    assert_eq!(other.get_cookie("auth-token").as_deref(), Some("new"));
    assert_eq!(original.get_cookie("auth-token").as_deref(), Some(TOKEN));
    assert_eq!(existing.get_cookie("auth-token").as_deref(), Some("other"));
    Ok(())
}

#[test]
fn rejects_modified_truncated_or_plaintext_sessions_without_falling_back() -> Result<()> {
    let (_root, session) = storage();
    session.replace_login(Some((TOKEN, 123)))?;
    let mut changed = fs::read(&session.path)?;
    *changed.last_mut().unwrap() ^= 1;
    for invalid in [&changed[..], &changed[..12], b"{}", b"broken"] {
        fs::write(&session.path, invalid)?;
        assert!(session.load_cookies().is_err());
        assert!(session.replace_login(None).is_err());
        assert!(session.save_cookie("unique_id", "value", DOMAIN).is_err());
        assert!(fs::read(&session.path)? == invalid);
    }
    assert!(session.replace_login(Some(("fresh", 123))).is_err());
    assert_eq!(fs::read(&session.path)?, b"broken");
    Ok(())
}

#[test]
fn migration_only_retires_a_verified_copy_and_never_reverses_sign_out() -> Result<()> {
    let (root, session) = storage();
    let previous = root.path().join("cookies");
    fs::write(&previous, b"invalid")?;
    assert!(session.migrate_from(&previous).is_err());
    assert!(!session.path.exists());
    assert_eq!(fs::read(&previous)?, b"invalid");

    session.replace_login(Some((TOKEN, 123)))?;
    let legacy = serde_json::to_vec(&session.load_cookies()?)?;
    fs::remove_file(&session.path)?;
    fs::write(&previous, &legacy)?;
    session.migrate_from(&previous)?;
    assert!(!previous.exists());
    assert_protected(&session.path);
    assert_eq!(session.get_cookie("auth-token").as_deref(), Some(TOKEN));

    // A crash after installing the new file leaves the original to clean up.
    fs::write(&previous, &legacy)?;
    session.migrate_from(&previous)?;
    assert!(!previous.exists());
    session.replace_login(None)?;
    fs::write(&previous, &legacy)?;
    session.migrate_from(&previous)?;
    assert!(session.get_cookie("auth-token").is_none());
    assert!(fs::read(previous)? == legacy);
    Ok(())
}

#[test]
fn custom_cli_files_are_upgraded_in_place_and_kept_private() -> Result<()> {
    let (root, mut session) = storage();
    session.path = root.path().join("my.cookies.json");
    fs::write(&session.path, b"{}")?;
    session.load_cookies()?;
    assert_protected(&session.path);
    session.save_cookie("auth-token", TOKEN, DOMAIN)?;
    assert_eq!(session.get_cookie("auth-token").as_deref(), Some(TOKEN));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for path in [
            session.path.as_path(),
            session.key_path()?,
            session.key_path()?.parent().unwrap(),
        ] {
            assert_eq!(fs::metadata(path)?.permissions().mode() & 0o077, 0);
        }
    }
    Ok(())
}

#[test]
fn concurrent_first_launches_share_one_complete_key() -> Result<()> {
    let (root, storage) = storage();
    let sessions: Vec<_> = (0..6)
        .map(|i| {
            CookieStorage::with_key_path(
                root.path().join(format!("session-{i}")),
                storage.key_path().unwrap().to_owned(),
            )
        })
        .collect();
    let barrier = std::sync::Barrier::new(sessions.len());
    std::thread::scope(|scope| {
        for session in &sessions {
            scope.spawn(|| {
                barrier.wait();
                session.replace_login(Some((TOKEN, 123))).unwrap();
            });
        }
    });
    for session in sessions {
        assert_eq!(session.get_cookie("auth-token").as_deref(), Some(TOKEN));
    }
    Ok(())
}

#[test]
fn background_saves_do_not_resurrect_a_login_after_sign_out() -> Result<()> {
    let (_root, session) = storage();
    session.replace_login(Some((TOKEN, 123)))?;
    let store = Arc::new(TrackingCookieStore::new());
    session.load_into_tracking_store(&store)?;
    let header = reqwest::header::HeaderValue::from_static("unique_id=fixture; Secure");
    store.set_cookies(
        &mut std::iter::once(&header),
        &"https://www.twitch.tv/".parse()?,
    );
    session.save_from_tracking_store(&store)?;
    assert_eq!(session.get_cookie("unique_id").as_deref(), Some("fixture"));
    assert_protected(&session.path);
    session.replace_login(None)?;
    session.save_from_tracking_store(&store)?;
    assert!(session.get_cookie("auth-token").is_none());
    assert_eq!(session.load_into_tracking_store(&store)?, 1);
    assert_eq!(store.get_cookies()[DOMAIN].len(), 1);
    Ok(())
}
