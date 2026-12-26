//! Agents as they really connect: MCP over HTTP to a running server.

#![expect(
    clippy::unwrap_used,
    reason = "test helpers fail the test by panicking; clippy.toml only covers #[test] bodies"
)]

mod access;
mod common;
mod http;
mod questions;
mod roles;
mod settings;
mod terminal;
mod vault;
mod wanted;
