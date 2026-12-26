//! agentkeys: which agent may use which secret.
//!
//! mcp-warden checks one call against one preset. This crate adds what a
//! person manages in the app: secrets (global or of one project), roles
//! that may use them, one token per role, a password that encrypts the
//! stored values, and one local server every agent connects to. A role's
//! grants are turned into mcp-warden presets, so every check, prompt and
//! audit record of a call is still mcp-warden's.

pub mod approvals;
pub mod book;
pub mod broker;
pub mod keychain;
pub mod log;
pub mod server;
pub mod vault;

pub use approvals::{Answer, Approvals, Pending, PendingKind, Scope, Source};
pub use book::{Book, Grant, Level, Role, SecretEntry, SendAs};
pub use broker::{Activity, Broker, UNLOCK_MINUTES};
pub use vault::{Kdf, VaultState};

/// Bytes as lowercase hex.
pub(crate) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    })
}
