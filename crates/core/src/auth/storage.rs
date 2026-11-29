//! Keeps the token in the OS credential store between runs: Windows
//! Credential Manager, or the Secret Service (GNOME Keyring, KWallet) on Linux.

use keyring::Entry;

use super::Token;
use crate::{Error, Result};

const SERVICE: &str = "wisp";
/// The project was called Wispcord up to 0.3.1. Logins saved under that name
/// are moved over the first time they're loaded.
const LEGACY_SERVICE: &str = "wispcord";
const ACCOUNT: &str = "token";

fn entry(service: &str) -> Result<Entry> {
    Entry::new(service, ACCOUNT).map_err(storage_error)
}

fn read(service: &str) -> Result<Option<Token>> {
    match entry(service)?.get_password() {
        Ok(raw) => Ok(Some(Token::new(raw))),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(err) => Err(storage_error(err)),
    }
}

fn delete(service: &str) -> Result<()> {
    match entry(service)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(err) => Err(storage_error(err)),
    }
}

/// Returns the saved token, or `None` if nothing is saved.
pub fn load() -> Result<Option<Token>> {
    if let Some(token) = read(SERVICE)? {
        return Ok(Some(token));
    }
    let Some(token) = read(LEGACY_SERVICE)? else {
        return Ok(None);
    };
    // Only drop the old entry once the new one is saved, so a failure
    // can't lose the login.
    save(&token)?;
    if let Err(err) = delete(LEGACY_SERVICE) {
        tracing::warn!(%err, "couldn't remove the login saved under the old name");
    }
    Ok(Some(token))
}

pub fn save(token: &Token) -> Result<()> {
    entry(SERVICE)?
        .set_password(token.expose())
        .map_err(storage_error)
}

/// Removes the saved token, including one saved under the old name. Does
/// nothing if none is saved.
pub fn clear() -> Result<()> {
    delete(SERVICE)?;
    delete(LEGACY_SERVICE)
}

fn storage_error(err: keyring::Error) -> Error {
    Error::Storage(err.to_string())
}
