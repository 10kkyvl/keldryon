//! A single local match. Only the trusted dispatcher writes the startup line.
pub(crate) mod simulation;

use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{Value, json};
use simulation::{MAX_TICKS, Mode, Race, Schedule};
use std::{
    io::{self, BufRead, Write},
    time::Duration,
};
use subtle::ConstantTimeEq;
use tokio::{
    net::{TcpListener, TcpStream},
    time::{Instant, sleep_until, timeout_at},
};
use tokio_tungstenite::{
    WebSocketStream, accept_hdr_async_with_config,
    tungstenite::{
        Error, Message,
        handshake::server::{ErrorResponse, Request},
        protocol::WebSocketConfig,
    },
};

type Socket = WebSocketStream<TcpStream>;
type Result<T> = std::result::Result<T, &'static str>;
const JOIN: Duration = Duration::from_secs(10);
const IO: Duration = Duration::from_millis(500);
const MAX_MS: u64 = 12_000;
const MAX_FRAME: usize = 128;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Setup {
    match_id: i64,
    first_id: i64,
    second_id: i64,
    first_ticket: String,
    second_ticket: String,
    #[serde(default)]
    mode: Mode,
    #[serde(default = "default_ms")]
    wall_ms: u64,
    #[serde(default = "default_journal")]
    journal_bytes: usize,
}

fn default_ms() -> u64 {
    MAX_MS
}

fn default_journal() -> usize {
    MAX_TICKS
}

impl Setup {
    fn read(input: impl BufRead) -> Result<Self> {
        let invalid = "invalid arena setup";
        let mut data = Vec::new();
        input
            .take(1024)
            .read_until(b'\n', &mut data)
            .map_err(|_| invalid)?;
        let setup: Self = serde_json::from_slice(&data).map_err(|_| invalid)?;
        let valid = |ticket: &str| {
            ticket.len() == 32
                && ticket
                    .bytes()
                    .all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
        };
        if !data.trim_ascii_start().starts_with(b"{")
            || data.last() != Some(&b'\n')
            || setup.match_id <= 0
            || setup.first_id <= 0
            || setup.second_id <= 0
            || setup.first_id == setup.second_id
            || !valid(&setup.first_ticket)
            || !valid(&setup.second_ticket)
            || setup.first_ticket == setup.second_ticket
            || !(1..=MAX_MS).contains(&setup.wall_ms)
            || !(1..=MAX_TICKS).contains(&setup.journal_bytes)
        {
            return Err(invalid);
        }
        Ok(setup)
    }

    fn seat(&self, req: &Request) -> Option<usize> {
        if req.uri() != "/arena" {
            return None;
        }
        let mut headers = req.headers().get_all("authorization").iter();
        let ticket = headers.next()?.as_bytes().strip_prefix(b"Bearer ")?;
        if headers.next().is_some() {
            return None;
        }
        [&self.first_ticket, &self.second_ticket]
            .iter()
            .position(|expected| bool::from(expected.as_bytes().ct_eq(ticket)))
    }
}

async fn admit(listener: TcpListener, setup: &Setup, deadline: Instant) -> Result<[Socket; 2]> {
    let mut seats = [None, None];
    while Instant::now() < deadline {
        let (stream, _) = listener.accept().await.map_err(|_| "io")?;
        let mut selected = None;
        let config = WebSocketConfig::default()
            .read_buffer_size(2048)
            .write_buffer_size(0)
            .max_write_buffer_size(4096)
            .max_message_size(Some(MAX_FRAME))
            .max_frame_size(Some(MAX_FRAME));
        let upgrade = accept_hdr_async_with_config(
            stream,
            |req: &Request, response| {
                selected = setup.seat(req).filter(|&seat| seats[seat].is_none());
                if selected.is_none() || Instant::now() >= deadline {
                    let mut denied = ErrorResponse::new(None);
                    *denied.status_mut() = hyper::StatusCode::UNAUTHORIZED;
                    return Err(denied);
                }
                Ok(response)
            },
            Some(config),
        );
        if let Ok(Ok(ws)) = timeout_at(deadline.min(Instant::now() + IO), upgrade).await
            && let Some(seat) = selected
        {
            seats[seat] = Some(ws);
            if seats.iter().all(Option::is_some) {
                break;
            }
        }
    }
    match seats {
        [Some(a), Some(b)] if Instant::now() < deadline => Ok([a, b]),
        _ => Err("join_timeout"),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Command {
    run: bool,
}

struct Session<'a> {
    setup: &'a Setup,
    race: Race,
    simulation_ns: u64,
}

impl Session<'_> {
    fn winner(&self) -> Option<i64> {
        self.race
            .winner()
            .map(|i| [self.setup.first_id, self.setup.second_id][i])
    }

    fn state(&self) -> Message {
        let mut event = json!({
            "event":"state", "match_id":self.setup.match_id, "ticks":self.race.inputs.len(),
            "positions":self.race.positions, "winner_id":self.winner(), "terminal":self.race.finished()
        });
        if self.race.finished() {
            event["inputs"] = json!(self.race.inputs);
        }
        Message::text(event.to_string())
    }

    async fn publish(&self, peers: &mut [Socket; 2], end: Instant) -> Result<()> {
        let [first, second] = peers;
        let snapshot = self.state();
        timeout_at(end.min(Instant::now() + IO), async {
            tokio::try_join!(first.send(snapshot.clone()), second.send(snapshot))
        })
        .await
        .map_err(|_| {
            if Instant::now() >= end {
                "time_limit"
            } else {
                "io"
            }
        })?
        .map_err(|_| "disconnected")?;
        Ok(())
    }

    async fn play(&mut self, mut peers: [Socket; 2]) -> Result<i64> {
        let start = Instant::now();
        let end = start + Duration::from_millis(self.setup.wall_ms);
        let mut schedule = Schedule::new(self.setup.mode, start);
        let mut received = [0_u16; 2];
        self.publish(&mut peers, end).await?;
        loop {
            let now = Instant::now();
            if now >= end {
                return Err("time_limit");
            }
            let due = schedule.due(now);
            let mut turn = None;
            if due.len() == 0 {
                let [first, second] = &mut peers;
                let (seat, input) = tokio::select! {
                    biased;
                    _ = sleep_until(schedule.wake(end)) => continue,
                    input = first.next() => (0, input),
                    input = second.next() => (1, input),
                };
                received[seat] += 1;
                if received[seat] > 512 {
                    return Err("input_limit");
                }
                match input {
                    Some(Ok(Message::Text(data))) if data.trim_start().starts_with('{') => {
                        let cmd: Command = serde_json::from_str(&data).map_err(|_| "protocol")?;
                        turn = schedule.command(seat, cmd.run);
                    }
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                    Some(Err(Error::Capacity(_))) => return Err("input_limit"),
                    Some(Ok(Message::Close(_)) | Err(Error::Io(_))) | None => {
                        return Err("disconnected");
                    }
                    _ => return Err("protocol"),
                }
            }
            for mask in due.chain(turn) {
                if Instant::now() >= end {
                    return Err("time_limit");
                }
                if self.race.inputs.len() >= self.setup.journal_bytes {
                    return Err("memory_limit");
                }
                // Account only for the handler. Do not charge the scheduler or socket waits.
                let before = std::time::Instant::now();
                self.race.step(mask);
                self.simulation_ns += before.elapsed().as_nanos() as u64;
                let delivery_deadline = end.min(Instant::now() + IO);
                let delivery = self.publish(&mut peers, end).await;
                if self.race.finished() {
                    // Native Godot discards queued packets on TCP EOF. Let clients
                    // consume the final frame and close within the delivery budget.
                    if delivery.is_ok() {
                        let [first, second] = &mut peers;
                        let _ = timeout_at(delivery_deadline, async {
                            tokio::join!(first.next(), second.next())
                        })
                        .await;
                    }
                    // Once decided, losing the final notification cannot revoke the outcome.
                    return self.winner().ok_or("draw");
                }
                delivery?;
            }
        }
    }
}

fn emit(data: Value) -> Result<()> {
    let mut out = io::stdout().lock();
    writeln!(out, "{data}")
        .and_then(|()| out.flush())
        .map_err(|_| "arena output failed")
}

pub(crate) async fn run() -> Result<()> {
    let setup = Setup::read(io::stdin().lock())?;
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|_| "arena bind failed")?;
    let port = listener
        .local_addr()
        .map_err(|_| "arena port unavailable")?
        .port();
    let deadline = Instant::now() + JOIN;
    emit(json!({"event":"ready","port":port}))?;
    let mut session = Session {
        setup: &setup,
        race: Race {
            positions: [0, 0],
            inputs: Vec::with_capacity(setup.journal_bytes),
        },
        simulation_ns: 0,
    };
    let outcome = match timeout_at(deadline, admit(listener, &setup, deadline)).await {
        Ok(Ok(peers)) => session.play(peers).await,
        Ok(Err(reason)) => Err(reason),
        Err(_) => Err("join_timeout"),
    };
    let mut receipt = match outcome {
        Ok(id) => json!({"event":"result","winner_id":id}),
        Err(reason) => json!({"event":"stopped","reason":reason}),
    };
    receipt["match_id"] = json!(setup.match_id);
    receipt["ticks"] = json!(session.race.inputs.len());
    receipt["simulation_ns"] = json!(session.simulation_ns);
    emit(receipt)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_ambiguous_seats_unbounded_budgets_and_extra_fields() {
        let base = json!({
            "match_id":1, "first_id":2, "second_id":3,
            "first_ticket":"a".repeat(32), "second_ticket":"b".repeat(32)
        });
        let read = |value: &Value| Setup::read(format!("{value}\n").as_bytes());
        assert!(read(&base).is_ok());
        for (key, value) in [
            ("first_ticket", json!("b".repeat(32))),
            ("first_ticket", json!("A".repeat(32))),
            ("first_ticket", json!("a".repeat(31))),
            ("first_id", json!(3)),
            ("second_id", json!(0)),
            ("match_id", json!(-1)),
            ("mode", json!("plugin")),
            ("mode", json!({"fixed": null})),
            ("wall_ms", json!(12_001)),
            ("journal_bytes", json!(241)),
            ("executable", json!("any")),
        ] {
            let mut setup = base.clone();
            setup[key] = value;
            assert!(read(&setup).is_err());
        }
        assert!(Setup::read(base.to_string().as_bytes()).is_err());
        assert!(Setup::read(format!("{base}{}\n", " ".repeat(1024)).as_bytes()).is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn joining_expires_without_a_connection() {
        let setup = Setup::read(
            format!(
                "{}\n",
                json!({
                    "match_id":1, "first_id":2, "second_id":3,
                    "first_ticket":"a".repeat(32), "second_ticket":"b".repeat(32)
                })
            )
            .as_bytes(),
        )
        .unwrap();
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let start = Instant::now();
        let deadline = start + JOIN;
        assert!(
            timeout_at(deadline, admit(listener, &setup, deadline))
                .await
                .is_err()
        );
        assert_eq!(Instant::now() - start, Duration::from_secs(10));
    }
}
