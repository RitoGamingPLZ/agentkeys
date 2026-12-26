//! The OS credential store, under agentkeys' own service name.

use keyring_core::{CredentialStore, Entry, Error};
use mcp_warden_core::error::{Result, WardenError};
use mcp_warden_core::keychain::KeychainStore;
use mcp_warden_core::secret::Secret;
use std::sync::Arc;

const SERVICE: &str = "agentkeys";

#[cfg(target_os = "macos")]
fn native_store() -> keyring_core::Result<Arc<CredentialStore>> {
    Ok(apple_native_keyring_store::keychain::Store::new()?)
}

#[cfg(target_os = "windows")]
fn native_store() -> keyring_core::Result<Arc<CredentialStore>> {
    Ok(windows_native_keyring_store::Store::new()?)
}

#[cfg(target_os = "linux")]
fn native_store() -> keyring_core::Result<Arc<CredentialStore>> {
    Ok(zbus_secret_service_keyring_store::Store::new()?)
}

/// Unlike mcp-warden's store this keeps no index entry: agentkeys knows
/// its secrets' names from its own file, and one entry listing them all
/// would outgrow what Windows Credential Manager holds.
#[derive(Debug)]
pub struct AppKeychain(());

impl AppKeychain {
    /// Open the OS store; an error means it is missing or locked.
    ///
    /// # Errors
    ///
    /// The store is missing or locked.
    pub fn open() -> Result<Self> {
        keyring_core::set_default_store(native_store().map_err(store_error)?);
        Ok(Self(()))
    }

    #[cfg(not(target_os = "windows"))]
    fn entry(name: &str) -> Result<Entry> {
        Entry::new(SERVICE, name).map_err(store_error)
    }

    /// Kept on this computer: the store's default would copy the entry to
    /// other computers of a domain account.
    #[cfg(target_os = "windows")]
    fn entry(name: &str) -> Result<Entry> {
        let local = std::collections::HashMap::from([("persistence", "Local")]);
        Entry::new_with_modifiers(SERVICE, name, &local).map_err(store_error)
    }
}

/// Only on Windows, and it writes to the account's real credential store:
/// run by hand with `cargo test -p agentkeys-broker -- --ignored`.
#[cfg(all(test, target_os = "windows"))]
mod tests {
    use super::*;

    #[test]
    #[ignore = "writes to the real credential store"]
    fn entries_stay_on_this_computer() {
        let kc = AppKeychain::open().unwrap();
        let name = "test/persistence";
        kc.set(name, Secret::new("x".into())).unwrap();
        let attributes = AppKeychain::entry(name).unwrap().get_attributes();
        kc.delete(name).unwrap();
        assert_eq!(attributes.unwrap()["persistence"], "Local");
    }
}

/// The store's error without the value it was given: some variants carry
/// the credential itself.
fn store_error(e: Error) -> WardenError {
    WardenError::Keychain(match e {
        Error::TooLong(_, max) => format!(
            "this value is too long for the system's credential store (at most {max} characters)"
        ),
        Error::BadEncoding(_) => "the stored value is not text".into(),
        other => other.to_string(),
    })
}

impl KeychainStore for AppKeychain {
    fn set(&self, name: &str, value: Secret) -> Result<()> {
        Self::entry(name)?
            .set_password(value.expose())
            .map_err(store_error)
    }

    fn get(&self, name: &str) -> Result<Option<Secret>> {
        match Self::entry(name)?.get_password() {
            Ok(value) => Ok(Some(Secret::new(value))),
            Err(Error::NoEntry) => Ok(None),
            Err(e) => Err(store_error(e)),
        }
    }

    fn delete(&self, name: &str) -> Result<()> {
        match Self::entry(name)?.delete_credential() {
            Ok(()) | Err(Error::NoEntry) => Ok(()),
            Err(e) => Err(store_error(e)),
        }
    }

    fn list_names(&self) -> Result<Vec<String>> {
        Err(WardenError::Keychain(
            "agentkeys lists its secrets from its own file".into(),
        ))
    }
}
