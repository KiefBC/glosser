//! Per-user storage shared by the dashboard and command-line client.
use std::path::PathBuf;

#[cfg(windows)]
const DATA_HOME: &str = "LOCALAPPDATA";
#[cfg(not(windows))]
const DATA_HOME: &str = "XDG_DATA_HOME";

fn user_data_dir(base: Option<PathBuf>, home: impl FnOnce() -> Option<PathBuf>) -> Option<PathBuf> {
    // Shortcuts and desktop launchers can start in arbitrary, even shared, directories.
    let (fallback, application) = if cfg!(windows) {
        ("AppData/Local", "Glosser")
    } else {
        // Preserve the existing settings, language files, artwork and account history.
        (".local/share", "twitch-miner")
    };
    let base = base
        .filter(|p| p.is_absolute())
        .or_else(|| home().filter(|p| p.is_absolute()).map(|p| p.join(fallback)))?;
    Some(base.join(application))
}

pub(crate) fn data_dir() -> Option<PathBuf> {
    user_data_dir(
        std::env::var_os(DATA_HOME).map(PathBuf::from),
        std::env::home_dir,
    )
}

/// The unbundled Mac client has always used a user-selected working directory.
pub fn default_cookies_path() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        Some("./cookies".into())
    }
    #[cfg(not(target_os = "macos"))]
    {
        data_dir().map(|dir| dir.join("cookies"))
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
