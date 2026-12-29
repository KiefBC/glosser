//! One-time import from the Windows builds that kept everything in LocalAppData.
use crate::core::{cache::ImageCache, cookies::CookieStorage};
use anyhow::{ensure, Context, Result};
use std::{fs, io, path::Path};

fn directory(path: &Path) -> Result<bool> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        metadata.is_dir(),
        "Expected a regular Glosser data directory"
    );
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const REPARSE_POINT: u32 = 0x400;
        ensure!(
            metadata.file_attributes() & REPARSE_POINT == 0,
            "Refusing to migrate through a directory link"
        );
    }
    Ok(true)
}

fn transfer(source: &Path, destination: &Path) -> Result<()> {
    // The portable drive may be on another volume. A retry must neither replace
    // a newer file nor delete the source of an interrupted copy.
    let parent = destination
        .parent()
        .context("Missing destination directory")?;
    if !directory(parent)? {
        fs::create_dir(parent)?;
    }
    if !destination.try_exists()? {
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        io::copy(&mut fs::File::open(source)?, temp.as_file_mut())?;
        temp.as_file().sync_all()?;
        temp.persist_noclobber(destination)?;
    }
    ensure!(
        fs::symlink_metadata(destination)?.is_file() && fs::read(source)? == fs::read(destination)?,
        "A portable data file already differs from the old copy"
    );
    fs::remove_file(source)?;
    Ok(())
}

fn import_files(old: &Path, data: &Path) -> Result<()> {
    for folder in ["", "lang", "cache"] {
        let source = old.join(folder);
        if !directory(&source)? {
            continue;
        }
        for entry in fs::read_dir(&source)? {
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                continue;
            }
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let target = match folder {
                "" if name == "settings.json" => data.join(name),
                "" if name
                    .strip_prefix("claims-")
                    .and_then(|s| s.strip_suffix(".json"))
                    .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())) =>
                {
                    data.join("history").join(name)
                }
                "cache" if name == "cache.json" || ImageCache::is_cache_file(name) => {
                    data.join(folder).join(name)
                }
                "lang" if name.ends_with(".json") => data.join(folder).join(name),
                _ => continue,
            };
            transfer(&entry.path(), &target)?;
        }
        if !folder.is_empty() {
            // Unknown files belong to the user. Only remove an empty folder.
            let _ = fs::remove_dir(&source);
        }
    }
    Ok(())
}

pub(super) fn prepare(data: &Path, profile: Option<&Path>) -> Result<()> {
    let pending = data.join(".importing");
    if !directory(data)? {
        let parent = data.parent().context("Missing executable directory")?;
        let staging = tempfile::tempdir_in(parent)?;
        fs::File::create_new(staging.path().join(".importing"))?;
        fs::rename(staging.path(), data)?;
    }
    // Existing portable folders are self-contained, including after sign-out.
    // Resume a first launch that was interrupted before the login was verified.
    if !pending.try_exists()? {
        return Ok(());
    }
    let old = profile.context("Could not locate the local Windows profile")?;
    if directory(old)? {
        import_files(old, data)?;
        CookieStorage::with_key_path(data.join("session.enc"), old.join("session.key"))
            .migrate_from(&old.join("cookies"))?;
    }
    fs::remove_file(pending)?;
    Ok(())
}

#[cfg(test)]
mod tests;
