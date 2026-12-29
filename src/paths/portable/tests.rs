use super::*;

const LEGACY: &[u8] = br#"{"www.twitch.tv":[{"name":"auth-token","value":"fixture-token","domain":"www.twitch.tv","path":"/","secure":true,"http_only":true}]}"#;

#[test]
fn first_launch_imports_recognized_files_and_keeps_the_key_outside_the_portable_folder(
) -> Result<()> {
    let root = tempfile::tempdir()?;
    let old = root.path().join("Profile");
    let data = root.path().join("GlosserData");
    fs::create_dir_all(old.join("cache"))?;
    fs::create_dir_all(old.join("lang"))?;
    let image = format!("cache/{}.png", "a".repeat(64));
    let files = [
        ("settings.json", "settings.json"),
        ("claims-42.json", "history/claims-42.json"),
        ("cache/cache.json", "cache/cache.json"),
        (&image, &image),
        ("lang/en.json", "lang/en.json"),
    ];
    for (path, _) in files {
        fs::write(old.join(path), path)?;
    }
    let unrelated = [
        "notes.txt",
        "claims-old.json",
        "cache/other.png",
        "lang/info.txt",
    ];
    for path in unrelated {
        fs::write(old.join(path), path)?;
    }
    fs::write(old.join("cookies"), LEGACY)?;
    prepare(&data, Some(&old))?;
    for (source, dest) in files {
        assert!(!old.join(source).exists());
        assert_eq!(fs::read_to_string(data.join(dest))?, source);
    }
    for path in unrelated {
        assert!(old.join(path).is_file());
    }
    assert!(!old.join("cookies").exists());
    assert!(!data.join(".importing").exists());
    assert!(!data.join("session.key").exists());
    let session = CookieStorage::with_key_path(data.join("session.enc"), old.join("session.key"));
    assert_eq!(
        session.get_cookie("auth-token").as_deref(),
        Some("fixture-token")
    );

    session.replace_login(None)?;
    fs::write(old.join("cookies"), LEGACY)?;
    prepare(&data, Some(&old))?;
    assert!(session.get_cookie("auth-token").is_none());
    assert!(old.join("cookies").is_file());
    Ok(())
}

#[test]
fn interrupted_import_preserves_the_source_until_a_good_key_is_available() -> Result<()> {
    let root = tempfile::tempdir()?;
    let old = root.path().join("Profile");
    let data = root.path().join("GlosserData");
    fs::create_dir(&old)?;
    fs::write(old.join("session.key"), b"invalid")?;
    fs::write(old.join("cookies"), LEGACY)?;
    assert!(prepare(&data, Some(&old)).is_err());
    assert!(data.join(".importing").is_file());
    assert_eq!(fs::read(old.join("session.key"))?, b"invalid");
    assert_eq!(fs::read(old.join("cookies"))?, LEGACY);
    assert!(!data.join("session.enc").exists());

    fs::remove_file(old.join("session.key"))?;
    prepare(&data, Some(&old))?;
    assert!(data.join("session.enc").is_file());
    assert!(!old.join("cookies").exists());
    assert!(!data.join(".importing").exists());
    Ok(())
}

#[test]
fn retry_never_overwrites_different_settings_and_resumes_matching_copies() -> Result<()> {
    let root = tempfile::tempdir()?;
    let old = root.path().join("Profile");
    let data = root.path().join("GlosserData");
    fs::create_dir(&old)?;
    fs::create_dir(&data)?;
    fs::write(data.join(".importing"), b"")?;
    fs::write(old.join("settings.json"), b"old")?;
    fs::write(data.join("settings.json"), b"current")?;
    assert!(prepare(&data, Some(&old)).is_err());
    assert_eq!(fs::read(old.join("settings.json"))?, b"old");
    assert_eq!(fs::read(data.join("settings.json"))?, b"current");
    fs::write(data.join("settings.json"), b"old")?;
    prepare(&data, Some(&old))?;
    assert!(!old.join("settings.json").exists());
    assert_eq!(fs::read(data.join("settings.json"))?, b"old");
    Ok(())
}

#[cfg(unix)]
#[test]
fn never_imports_through_a_directory_link() -> Result<()> {
    let root = tempfile::tempdir()?;
    let old = root.path().join("Profile");
    let data = root.path().join("GlosserData");
    fs::create_dir(&old)?;
    fs::write(old.join("cookies"), LEGACY)?;
    std::os::unix::fs::symlink(&old, &data)?;
    assert!(prepare(&data, Some(&old)).is_err());
    assert_eq!(fs::read(old.join("cookies"))?, LEGACY);
    Ok(())
}
