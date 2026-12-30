//! Application data and the separate, per-user session encryption key.
use std::path::{Path, PathBuf};

#[cfg(any(windows, test))]
mod portable;
#[cfg(windows)]
const DATA_HOME: &str = "LOCALAPPDATA";
#[cfg(not(windows))]
const DATA_HOME: &str = "XDG_DATA_HOME";

fn user_data_dir(base: Option<PathBuf>, home: impl FnOnce() -> Option<PathBuf>) -> Option<PathBuf> {
    let (fallback, application) = if cfg!(windows) {
        ("AppData/Local", "Glosser")
    } else {
        (".local/share", "glosser")
    };
    let base = base
        .filter(|p| p.is_absolute())
        .or_else(|| home().filter(|p| p.is_absolute()).map(|p| p.join(fallback)))?;
    Some(base.join(application))
}

fn profile_dir() -> Option<PathBuf> {
    user_data_dir(
        std::env::var_os(DATA_HOME).map(PathBuf::from),
        std::env::home_dir,
    )
}

#[cfg(windows)]
pub(crate) fn data_dir() -> Option<PathBuf> {
    // A shortcut can supply any working directory. Anchor portable data to the EXE.
    std::env::current_exe()
        .ok()?
        .parent()
        .map(|dir| dir.join("GlosserData"))
}

#[cfg(not(windows))]
pub(crate) fn data_dir() -> Option<PathBuf> {
    profile_dir()
}

/// Run before reading settings, including CLI commands that bypass the default login.
#[cfg(not(windows))]
pub fn migrate_data_dir() -> anyhow::Result<()> {
    if let Some(directory) = data_dir() {
        move_legacy_directory(&directory)?;
    }
    Ok(())
}

#[cfg(not(windows))]
fn move_legacy_directory(directory: &Path) -> anyhow::Result<()> {
    use std::{fs, io::ErrorKind};

    // An existing Glosser profile is authoritative, even after signing out.
    if directory.try_exists()? {
        return Ok(());
    }
    let legacy = directory.with_file_name("twitch-miner");
    match fs::symlink_metadata(&legacy) {
        Ok(metadata) if metadata.is_dir() => {
            // Rename siblings together to preserve permissions and avoid a partial import.
            fs::rename(legacy, directory)?;
        }
        Ok(_) => anyhow::bail!("The old Glosser data path is not a regular directory."),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

pub(crate) fn session_key() -> Option<PathBuf> {
    #[cfg(windows)]
    let directory = profile_dir()?;
    #[cfg(target_os = "macos")]
    let directory = std::env::home_dir()?.join("Library/Application Support/Glosser Keys");
    #[cfg(not(any(windows, target_os = "macos")))]
    let directory = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|base| base.is_absolute())
        .or_else(|| std::env::home_dir().map(|home| home.join(".local/state")))?
        .join("glosser");
    directory
        .is_absolute()
        .then(|| directory.join("session.key"))
}

pub(crate) fn history_path(user_id: i64) -> Option<PathBuf> {
    let directory = data_dir()?;
    #[cfg(windows)]
    let directory = directory.join("history");
    Some(directory.join(format!("claims-{user_id}.json")))
}

/// The unbundled Mac client has always used a user-selected working directory.
pub fn default_cookies_path() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        Some("./session.enc".into())
    }
    #[cfg(not(target_os = "macos"))]
    {
        data_dir().map(|dir| dir.join("session.enc"))
    }
}

/// Run once before loading preferences or starting any background workers.
pub fn prepare_storage(session: &Path) -> anyhow::Result<()> {
    #[cfg(windows)]
    {
        let dir = session
            .parent()
            .ok_or_else(|| anyhow::anyhow!("Missing portable folder"))?;
        portable::prepare(dir, profile_dir().as_deref())
    }
    #[cfg(not(windows))]
    {
        crate::core::cookies::CookieStorage::new(session.to_owned())
            .migrate_from(&session.with_file_name("cookies"))
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(windows))]
    #[test]
    fn upgrade_moves_the_whole_profile_once() {
        let root = tempfile::tempdir().unwrap();
        let legacy = root.path().join("twitch-miner");
        let current = root.path().join("glosser");
        move_legacy_directory(&current).unwrap();
        assert!(!current.exists());

        std::fs::create_dir_all(legacy.join("cache")).unwrap();
        let files = [
            "settings.json",
            "claims-42.json",
            "cache/image",
            "session.enc",
        ];
        for file in files {
            std::fs::write(legacy.join(file), file).unwrap();
        }
        move_legacy_directory(&current).unwrap();
        move_legacy_directory(&current).unwrap();
        assert!(!legacy.exists());
        for file in files {
            assert_eq!(std::fs::read_to_string(current.join(file)).unwrap(), file);
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn upgrade_never_imports_an_old_login_into_an_existing_profile() {
        let root = tempfile::tempdir().unwrap();
        let legacy = root.path().join("twitch-miner");
        let current = root.path().join("glosser");
        std::fs::create_dir(&legacy).unwrap();
        std::fs::create_dir(&current).unwrap();
        std::fs::write(legacy.join("session.enc"), b"old").unwrap();

        move_legacy_directory(&current).unwrap();
        assert!(!current.join("session.enc").exists());
        assert_eq!(std::fs::read(legacy.join("session.enc")).unwrap(), b"old");
    }

    #[test]
    fn absolute_user_directory_takes_precedence_and_supports_non_ascii_paths() {
        let custom = std::env::temp_dir().join("Glösser data");
        let dir = user_data_dir(Some(custom.clone()), || panic!("home isn't needed")).unwrap();
        #[cfg(windows)]
        assert_eq!(dir, custom.join("Glosser"));
        #[cfg(not(windows))]
        assert_eq!(dir, custom.join("glosser"));
    }

    #[test]
    fn missing_or_relative_paths_never_select_the_current_directory() {
        let home = std::env::temp_dir().join("home");
        for base in [None, Some("".into()), Some("relative".into())] {
            assert_eq!(user_data_dir(base.clone(), || None), None);
            assert_eq!(user_data_dir(base.clone(), || Some(".".into())), None);
            let dir = user_data_dir(base, || Some(home.clone())).unwrap();
            #[cfg(windows)]
            assert_eq!(dir, home.join("AppData/Local/Glosser"));
            #[cfg(not(windows))]
            assert_eq!(dir, home.join(".local/share/glosser"));
        }
    }
}
