//! Keeps the token in the OS credential store between runs: Windows
//! Credential Manager, or the Secret Service (GNOME Keyring, KWallet) on Linux.

use keyring::Entry;

use super::Token;
use crate::{Error, Result};

const SERVICE: &str = "wispcord";
const ACCOUNT: &str = "token";

fn entry() -> Result<Entry> {
    Entry::new(SERVICE, ACCOUNT).map_err(storage_error)
}

/// Returns the saved token, or `None` if nothing is saved.
pub fn load() -> Result<Option<Token>> {
    match entry()?.get_password() {
        Ok(raw) => Ok(Some(Token::new(raw))),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(err) => Err(storage_error(err)),
    }
}

pub fn save(token: &Token) -> Result<()> {
    entry()?.set_password(token.expose()).map_err(storage_error)
}

/// Removes the saved token. Does nothing if none is saved.
pub fn clear() -> Result<()> {
    match entry()?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(err) => Err(storage_error(err)),
    }
}

fn storage_error(err: keyring::Error) -> Error {
    Error::Storage(err.to_string())
}
