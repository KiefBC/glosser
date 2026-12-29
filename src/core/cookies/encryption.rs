//! Session files are versioned independently of the cookie JSON inside them.
use anyhow::{anyhow, ensure, Context, Result};
use orion::aead::{self, SecretKey};
use std::{
    fs,
    io::{self, Write},
    path::Path,
};
use tempfile::NamedTempFile;
use zeroize::Zeroizing;

const HEADER: &[u8] = b"Glosser\0\x01";
const KEY_SIZE: usize = 32;

#[derive(Debug, thiserror::Error)]
#[error("The saved login cannot be opened with this user profile")]
pub(super) struct Locked;

fn read_key(path: &Path) -> Result<Option<SecretKey>> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        metadata.is_file() && metadata.len() == KEY_SIZE as u64,
        "Invalid session key file"
    );
    let bytes = Zeroizing::new(fs::read(path)?);
    ensure!(bytes.len() == KEY_SIZE, "Invalid session key length");
    Ok(Some(
        SecretKey::try_from(bytes.as_slice()).map_err(|_| anyhow!("Invalid session key"))?,
    ))
}

fn get_or_create_key(path: &Path) -> Result<SecretKey> {
    if let Some(key) = read_key(path)? {
        return Ok(key);
    }
    let directory = path.parent().context("Missing session key directory")?;
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(directory)?;

    // Two fresh installations may start together. Publish a complete private
    // key atomically and never overwrite a key another process already uses.
    let key = SecretKey::generate().map_err(|_| anyhow!("Could not generate session key"))?;
    let mut temp = NamedTempFile::new_in(directory)?;
    temp.write_all(key.unprotected_as_ref())?;
    temp.as_file().sync_all()?;
    match temp.persist_noclobber(path) {
        Ok(_) => Ok(key),
        Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => {
            read_key(path)?.context("Missing session key")
        }
        Err(e) => Err(e.error.into()),
    }
}

pub(super) fn encrypt(key_path: &Path, bytes: &[u8]) -> Result<Vec<u8>> {
    let key = get_or_create_key(key_path)?;
    // Orion supplies a fresh random XChaCha20 nonce for each authenticated seal.
    let ciphertext = aead::seal(&key, bytes).map_err(|_| anyhow!("Could not encrypt session"))?;
    Ok([HEADER, &ciphertext].concat())
}

pub(super) fn decrypt(key_path: &Path, bytes: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    let sealed = bytes
        .strip_prefix(HEADER)
        .context("Unknown session format")?;
    let key = read_key(key_path)?.ok_or(Locked)?;
    aead::open(&key, sealed)
        .map(Zeroizing::new)
        .map_err(|_| Locked.into())
}

pub(super) fn encrypted(bytes: &[u8]) -> bool {
    bytes.starts_with(HEADER)
}
