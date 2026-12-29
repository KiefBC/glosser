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
        (".local/share", "twitch-miner")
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

    #[test]
    fn absolute_user_directory_takes_precedence_and_supports_non_ascii_paths() {
        let custom = std::env::temp_dir().join("Glösser data");
        let dir = user_data_dir(Some(custom.clone()), || panic!("home isn't needed")).unwrap();
        #[cfg(windows)]
        assert_eq!(dir, custom.join("Glosser"));
        #[cfg(not(windows))]
        assert_eq!(dir, custom.join("twitch-miner"));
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
            assert_eq!(dir, home.join(".local/share/twitch-miner"));
        }
    }
}
