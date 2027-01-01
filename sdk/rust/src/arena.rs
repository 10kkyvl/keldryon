use crate::{
    ArenaTicketOutput, Error, Https,
    guest::{Socket, read, upgrade, ws_error},
    is_hex,
    rpc::{MAX_SAFE, TIMEOUT},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};
use tungstenite::Message;

/// One checked player snapshot. Seat through held are present only on the API socket.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArenaState {
    pub event: String,
    pub match_id: i64,
    pub ticks: u16,
    pub positions: [u8; 2],
    #[serde(deserialize_with = "crate::required")]
    pub winner_id: Option<i64>,
    pub terminal: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inputs: Option<Vec<u8>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seat: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ready: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub epoch: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accepted: Option<[u16; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub held: Option<[bool; 2]>,
}
redact!(ArenaState);

/// One socket per match. Drop or close the handle to cancel.
pub struct Arena {
    socket: Option<Socket>,
    match_id: i64,
    active: bool,
    tick: Option<u16>,
    stopped: &'static str,
}
redact!(Arena);

impl Https {
    pub fn active_arena(&self, token: &str, match_id: i64) -> Result<Arena, Error> {
        Arena::open(self, token, match_id, true)
    }
}

impl Arena {
    /// Resolve only the configured HTTPS worker for this ticket.
    pub fn connect_https(
        match_id: i64,
        ticket: &ArenaTicketOutput,
        nodes: &HashMap<String, Https>,
    ) -> Result<Self, Error> {
        let dest = nodes
            .get(&ticket.server)
            .ok_or(Error::local("unknown_server"))?;
        Self::open(dest, &ticket.ticket, match_id, false)
    }
    /// Spend one player's arena.ticket, resolving only a configured loopback port.
    pub fn connect(
        match_id: i64,
        ticket: &ArenaTicketOutput,
        ports: &HashMap<String, u16>,
    ) -> Result<Self, Error> {
        let port = *ports
            .get(&ticket.server)
            .ok_or(Error::local("unknown_server"))?;
        Self::open(&Https::loopback(port)?, &ticket.ticket, match_id, false)
    }

    /// Open or resume directly on a trusted API port.
    pub fn active(port: u16, token: &str, match_id: i64) -> Result<Self, Error> {
        Https::loopback(port)?.active_arena(token, match_id)
    }

    fn open(dest: &Https, token: &str, match_id: i64, active: bool) -> Result<Self, Error> {
        if !(1..=MAX_SAFE).contains(&match_id) {
            return Err(Error::local("invalid_input"));
        }
        if !is_hex(token, if active { 64 } else { 32 }) {
            return Err(Error::local("invalid_credentials"));
        }
        let socket = upgrade(
            dest,
            Instant::now() + TIMEOUT,
            "/arena",
            &format!("Bearer {token}"),
            active.then_some(("x-keldryon-match", match_id)),
        )?;
        Ok(Self {
            socket: Some(socket),
            match_id,
            active,
            tick: None,
            stopped: "closed",
        })
    }

    pub fn send(&mut self, run: bool) -> Result<(), Error> {
        self.write(run, None)
    }

    pub fn send_at(&mut self, run: bool, seq: u16) -> Result<(), Error> {
        self.write(run, Some(seq))
    }

    fn write(&mut self, run: bool, seq: Option<u16>) -> Result<(), Error> {
        let socket = self.socket.as_mut().ok_or(Error::local(self.stopped))?;
        let text = match (self.active, seq) {
            (false, None) => format!(r#"{{"run":{run}}}"#),
            (true, Some(n @ 1..=512)) => format!(r#"{{"run":{run},"seq":{n}}}"#),
            _ => return Err(Error::local("invalid_input")),
        };
        socket.get_mut().tcp.deadline = Instant::now() + TIMEOUT;
        if let Err(error) = socket.send(Message::text(text)) {
            self.socket = None;
            return Err(ws_error(error));
        }
        Ok(())
    }

    pub fn recv(&mut self) -> Result<ArenaState, Error> {
        self.recv_timeout(Duration::from_secs(30))
    }

    /// A timeout, malformed snapshot, terminal event or transport failure releases the socket.
    pub fn recv_timeout(&mut self, wait: Duration) -> Result<ArenaState, Error> {
        let mut socket = self.socket.take().ok_or(Error::local(self.stopped))?;
        socket.get_mut().tcp.deadline = Instant::now() + wait.min(Duration::from_secs(30));
        let s: ArenaState = read(&mut socket, false)?;
        if !self.valid(&s) {
            return Err(Error::local("invalid_response"));
        }
        self.tick = Some(s.ticks);
        if !s.terminal {
            self.socket = Some(socket)
        }
        Ok(s)
    }

    fn valid(&self, s: &ArenaState) -> bool {
        let [x, y] = s.positions;
        let reached = x == 10 || y == 10;
        let limit = self.active && s.mode.as_deref() == Some("fixed") && s.ticks == 240;
        if s.event != "state"
            || s.match_id != self.match_id
            || s.ticks > 240
            || u16::from(x.max(y)) > s.ticks.min(10)
            || s.terminal != (reached || limit)
            || s.winner_id.is_some() != (reached && x != y)
            || s.winner_id.is_some_and(|id| !(1..=MAX_SAFE).contains(&id))
            || s.inputs.is_some() != (self.active || s.terminal)
        {
            return false;
        }
        if let Some(masks) = &s.inputs
            && (masks.len() != usize::from(s.ticks)
                || masks.iter().any(|m| *m > 3)
                || masks.iter().map(|m| m & 1).sum::<u8>() != x
                || masks.iter().map(|m| m >> 1).sum::<u8>() != y)
        {
            return false;
        }
        if !self.active {
            return s.ticks == self.tick.map_or(0, |t| t + 1)
                && s.seat.is_none()
                && s.ready.is_none()
                && s.epoch.is_none()
                && s.mode.is_none()
                && s.accepted.is_none()
                && s.held.is_none();
        }
        s.ticks >= self.tick.unwrap_or(0)
            && matches!(s.seat, Some(0 | 1))
            && s.ready.is_some()
            && matches!(s.epoch, Some(1..=MAX_SAFE))
            && matches!(s.mode.as_deref(), Some("turn" | "fixed"))
            && matches!(s.accepted, Some([0..=512, 0..=512]))
            && s.held.is_some()
    }

    pub fn close(&mut self) {
        if self.socket.take().is_some() {
            self.stopped = "cancelled"
        }
    }
}
