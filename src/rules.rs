//! Versioned interface for a trusted, statically linked team game.
//!
//! The server owns admission, identities, version checks and the final write.
//! Handlers are deterministic functions of the supplied data. Each invocation
//! runs in a fresh copy of the server executable. Never use external effects,
//! process-local memory, stdout or secrets in the game implementation.

mod relay;
mod worker;
pub(crate) use relay::Relay;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{process::ExitCode, sync::OnceLock};

/// Host interface version, independent of the game's rules revision.
pub const API_VERSION: u32 = 1;
/// Maximum compact JSON command size in UTF-8 bytes.
pub const COMMAND_BYTES: usize = 1024;
/// Maximum compact JSON board size in UTF-8 bytes.
pub const STATE_BYTES: usize = 8192;

/// One server-assigned position. Slice order is stable throughout the game.
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub struct Seat {
    pub account_id: i64,
    /// The first party is team 1 and the second is team 2.
    pub team: i32,
}

/// An accepted event advances the host version once.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Transition<S> {
    pub state: S,
    /// Return a team number to finish or `None` to continue.
    pub winner: Option<i32>,
}

/// Neither error advances the game. No handler messages reach players.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub enum Fault {
    /// Invalid command or illegal action.
    Rejected,
    /// Handler failure or incompatible saved state.
    Unavailable,
}

/// Implement this trait in the studio's crate and call [`crate::run_with`].
pub trait Game {
    /// Declare the interface version your implementation was written for.
    const API: u32;
    /// Lowercase ASCII letters, digits and underscores, 1–32 bytes.
    const KEY: &'static str;
    /// Positive, pinned when matched. Change when semantics or state change.
    const REVISION: i32;
    /// Seats per side, from two to four.
    const TEAM_SIZE: usize = 2;

    /// A JSON object visible to every participant.
    type State: Serialize + DeserializeOwned;
    /// A JSON object. Use strict deserialization to reject extra fields.
    type Command: DeserializeOwned;

    /// Create the board after all seats accept.
    fn start(roster: &[Seat]) -> Result<Self::State, Fault>;

    /// `actor` indexes the authenticated sender's seat in `roster`.
    fn step(
        roster: &[Seat],
        actor: usize,
        state: Self::State,
        command: Self::Command,
    ) -> Result<Transition<Self::State>, Fault>;
}

struct Registration {
    key: &'static str,
    revision: i32,
    team_size: usize,
}

static GAME: OnceLock<Registration> = OnceLock::new();

pub(crate) fn initialize<G: Game>() -> Option<ExitCode> {
    if G::API != API_VERSION
        || !(1..=32).contains(&G::KEY.len())
        || !G::KEY
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        || G::REVISION <= 0
        || !(2..=4).contains(&G::TEAM_SIZE)
        || GAME
            .set(Registration {
                key: G::KEY,
                revision: G::REVISION,
                team_size: G::TEAM_SIZE,
            })
            .is_err()
    {
        eprintln!(r#"{{"event":"error","reason":"incompatible game registration"}}"#);
        return Some(ExitCode::FAILURE);
    }
    worker::dispatch::<G>()
}

pub(crate) fn current() -> (&'static str, i32) {
    GAME.get()
        .map_or((Relay::KEY, Relay::REVISION), |g| (g.key, g.revision))
}

pub(crate) fn team_size() -> usize {
    GAME.get().map_or(Relay::TEAM_SIZE, |g| g.team_size)
}

fn validate(key: &str, revision: i32, roster: &[Seat]) -> Result<(), Fault> {
    let n = team_size();
    if (key, revision) != current()
        || roster.len() != 2 * n
        || roster.iter().enumerate().any(|(i, s)| {
            s.account_id <= 0
                || s.team != 1 + (i / n) as i32
                || roster[..i]
                    .iter()
                    .any(|other| other.account_id == s.account_id)
        })
    {
        return Err(Fault::Unavailable);
    }
    Ok(())
}

pub(crate) async fn start(key: &str, revision: i32, roster: &[Seat]) -> Result<Value, Fault> {
    validate(key, revision, roster)?;
    let initial = worker::invoke(roster, None).await?;
    if initial.winner.is_some() {
        return Err(Fault::Unavailable);
    }
    Ok(initial.state)
}

pub(crate) async fn step(
    key: &str,
    revision: i32,
    roster: &[Seat],
    actor: i64,
    state: Value,
    command: Value,
) -> Result<Transition<Value>, Fault> {
    validate(key, revision, roster)?;
    let actor = roster
        .iter()
        .position(|s| s.account_id == actor)
        .ok_or(Fault::Rejected)?;
    if !command.is_object() || command.to_string().len() > COMMAND_BYTES {
        return Err(Fault::Rejected);
    }
    if !state.is_object() || state.to_string().len() > STATE_BYTES {
        return Err(Fault::Unavailable);
    }
    worker::invoke(
        roster,
        Some(worker::Event {
            actor,
            state,
            command,
        }),
    )
    .await
}
