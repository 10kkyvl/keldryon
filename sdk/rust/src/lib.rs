//! Blocking clients for a trusted Keldryon listener on HTTPS or IPv4 loopback.
//!
//! A call sends at most one request. Keep the original input when a mutation's
//! outcome is uncertain. Read committed state before deciding to retry. Keep
//! credentials in private storage and keep transport tracing disabled.
//!
//! ```no_run
//! use keldryon_sdk::*;
//! fn load(port: u16, token: &str, id: i64) -> Result<Value, Error> {
//!     let player = PlayerClient::new(port, token)?;
//!     Ok(player.profile_get(&ProfileGetInput { owner_id: id })?.data)
//! }
//! ```
//!
//! Roles and wire fields are checked at compile time.
//!
//! ```compile_fail
//! use keldryon_sdk::*;
//! fn grant(player: &PlayerClient) {
//!     player.admin_grant(&AdminGrantInput { role: "support".into() }).unwrap();
//! }
//! ```
//! ```compile_fail
//! use keldryon_sdk::*;
//! fn issue(admin: &AdminClient) {
//!     admin.auth_me(&AuthMeInput {}).unwrap();
//! }
//! ```
//! ```compile_fail
//! use keldryon_sdk::*;
//! fn start(public: &PublicClient) {
//!     public.server_started(&ServerStartedInput { match_id: 1 }).unwrap();
//! }
//! ```
//! ```compile_fail
//! use keldryon_sdk::*;
//! fn read(server: &ServerClient) {
//!     server.wallet_get(&WalletGetInput {}).unwrap();
//! }
//! ```
//! ```compile_fail
//! use keldryon_sdk::*;
//! let input = ProfilePutInput { data: json!(1), version: 0 };
//! ```
//! ```compile_fail
//! use keldryon_sdk::*;
//! fn cursor(page: AdminPlayersOutput) -> i64 { page.next }
//! ```
#![forbid(unsafe_code)]

use serde::{Deserialize, Deserializer, Serialize};
use std::fmt;

pub use serde_json::{Value, json};

// Prevent accidental credential, room and payload disclosure in diagnostics.
macro_rules! redact {
    ($ty:ty) => {
        impl std::fmt::Debug for $ty {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(concat!(stringify!($ty), " { .. }"))
            }
        }
    };
}

mod arena;
mod guest;
mod https;
mod operations;
mod rotation;
mod rpc;

pub use arena::{Arena, ArenaState};
pub use guest::resume::{
    ResumableCommand, ResumableEvent, ResumableGuest, ResumableRejection, ResumeInfo,
};
pub use guest::{Guest, GuestCommand, GuestEvent, GuestRejection};
pub use https::{Https, RoutedMove, routed_move_https};
pub use operations::*;
pub use rotation::{Credentials, PendingRotation, Rotation, resume_rotation, rotate_secret};
pub use rpc::{AdminClient, PlayerClient, PublicClient, ServerClient};

/// Failures carry only known codes, never the original transport or JSON error.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct Error {
    /// HTTP status when received. Zero for local and socket failures.
    pub status: u16,
    pub code: &'static str,
}

impl Error {
    fn new(status: u16, code: &'static str) -> Self {
        Self { status, code }
    }

    fn local(code: &'static str) -> Self {
        Self::new(0, code)
    }

    /// A write may have committed. This does not authorize automatic replay.
    pub fn outcome_unknown(&self) -> bool {
        self.status >= 500
            || matches!(
                self.code,
                "timeout" | "transport" | "invalid_response" | "storage" | "outcome_unknown"
            )
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Keldryon request failed ({}, {})",
            self.status, self.code
        )
    }
}

impl std::error::Error for Error {}

// In serde a plain Option accepts both a missing key and a null value.
// A key marked optional may be omitted, but a present value must match T.
fn optional<'de, T: Deserialize<'de>, D: Deserializer<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

// A nullable scalar must still be present.
fn required<'de, T: Deserialize<'de>, D: Deserializer<'de>>(d: D) -> Result<T, D::Error> {
    T::deserialize(d)
}

// User-built JSON can be deeper than a serde_json decoder would accept.
// Check before recursing into its serializer, even for a small encoded body.
fn bounded_json<S: serde::Serializer>(value: &Value, serializer: S) -> Result<S::Ok, S::Error> {
    if !rpc::safe_json(value, 128) {
        return Err(serde::ser::Error::custom("invalid_input"));
    }
    value.serialize(serializer)
}

fn is_hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}
