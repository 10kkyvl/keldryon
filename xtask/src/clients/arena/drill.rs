//! Independent state and wire expectations for an actual two-seat game.
use super::*;
use crate::database::load::relay::Socket;
use std::{io::Write, time::Instant};

type Seat = WebSocket<TcpStream>;

pub(super) struct Race {
    worker: Worker,
    players: [Seat; 2],
}

impl Race {
    pub(super) fn start(root: &Path, mut setup: Value, duplicates: bool) -> Result<Self> {
        setup["match_id"] = json!(7);
        setup["first_id"] = json!(8);
        setup["second_id"] = json!(9);
        for field in ["first_ticket", "second_ticket"] {
            setup[field] = json!(&crate::checks::token()?[..32]);
        }
        let worker = Worker::launch(root, setup, String::new())?;
        if duplicates {
            worker.seat(&crate::checks::token()?[..32], true)?;
        }
        let players = if duplicates {
            let second = worker.join("second_ticket", true)?;
            [worker.join("first_ticket", false)?, second]
        } else {
            [
                worker.join("first_ticket", false)?,
                worker.join("second_ticket", false)?,
            ]
        };
        let mut race = Self { worker, players };
        race.require(0, [0, 0])?;
        Ok(race)
    }

    fn read(&mut self, tick: u64) -> Result<Value> {
        let message = snapshot(&mut self.players[0])?;
        ensure!(
            message == snapshot(&mut self.players[1])?
                && message["event"] == "state"
                && message["ticks"] == tick
                && message["match_id"] == self.worker.setup["match_id"],
            "Arena seat snapshots disagree"
        );
        Ok(message)
    }
    pub(super) fn require(&mut self, tick: u64, positions: [u64; 2]) -> Result<Value> {
        let state = self.read(tick)?;
        Self::check_positions(&state, positions)?;
        Ok(state)
    }
    fn check_positions(state: &Value, positions: [u64; 2]) -> Result<()> {
        let terminal = positions.contains(&10);
        ensure!(
            state["positions"] == json!(positions) && state["terminal"] == terminal,
            "Arena positions mismatch"
        );
        if !terminal {
            ensure!(
                state.get("winner_id") == Some(&Value::Null) && state.get("inputs").is_none(),
                "Nonterminal Arena returned a receipt"
            );
        }
        Ok(())
    }

    pub(super) fn send(&mut self, seat: usize, run: bool) -> Result<()> {
        self.players[seat].send(tungstenite::Message::text(json!({"run":run}).to_string()))?;
        Ok(())
    }

    fn play(&mut self, seat: usize, pause: Duration) -> Result<Value> {
        if !pause.is_zero() {
            thread::sleep(pause);
        }
        self.send(seat, true)?;
        self.send(1 - seat, false)?;
        let mut inputs = Vec::new();
        let mut positions = [0, 0];
        let mut moving = false;
        for tick in 1..=240 {
            let state = self.read(tick)?;
            moving |= state["positions"][seat]
                .as_u64()
                .context("Missing position")?
                > 0;
            positions[seat] += u64::from(moving);
            inputs.push(usize::from(moving) << seat);
            Self::check_positions(&state, positions)?;
            if state["terminal"] == true {
                let winner = if seat == 0 { "first_id" } else { "second_id" };
                ensure!(
                    state["inputs"] == json!(inputs)
                        && state["winner_id"] == self.worker.setup[winner],
                    "Invalid replay or winner"
                );
                return Ok(state);
            }
        }
        bail!("Race did not terminate")
    }

    pub(super) fn receipt(self, ticks: u64, reason: Option<&str>, winner: u64) -> Result<u64> {
        let mut result = Worker::finish(self.worker.peer, self.worker.port)?;
        let elapsed = result
            .as_object_mut()
            .and_then(|r| r.remove("simulation_ns"))
            .and_then(|ns| ns.as_u64())
            .context("Invalid simulation time")?;
        let expected = match reason {
            Some(reason) => json!({"event":"stopped","match_id":7,"ticks":ticks,"reason":reason}),
            None => json!({"event":"result","match_id":7,"ticks":ticks,"winner_id":winner}),
        };
        ensure!(result == expected, "Receipt disagrees with final state");
        Ok(elapsed)
    }
}

pub(super) fn play_allocated(worker: Worker, pause: Duration) -> Result<(Value, u128)> {
    let start = Instant::now();
    let players = [
        worker.join("first_ticket", false)?,
        worker.join("second_ticket", false)?,
    ];
    let mut race = Race { worker, players };
    race.require(0, [0, 0])?;
    let state = race.play(0, pause)?;
    let elapsed = start.elapsed().as_nanos();
    let mut outcome = Worker::finish(race.worker.peer, race.worker.port)?;
    let event = outcome.as_object_mut().and_then(|obj| obj.remove("event"));
    ensure!(
        event == Some(json!("result"))
            && outcome["winner_id"] == state["winner_id"]
            && outcome["match_id"] == state["match_id"]
            && outcome["ticks"] == state["ticks"]
            && outcome["simulation_ns"]
                .as_u64()
                .is_some_and(|v| u128::from(v) <= elapsed),
        "Inconsistent Arena timing or result"
    );
    Ok((outcome, elapsed))
}

fn functional(root: &Path) -> Result<()> {
    for (seat, pause) in [0, 250].into_iter().enumerate() {
        let mut race = Race::start(root, json!({}), false)?;
        let finish = race.play(seat, Duration::from_millis(pause))?;
        let ticks = finish["ticks"].as_u64().context("Missing final tick")?;
        ensure!(
            pause == 0 || ticks >= 14,
            "Expected idle ticks before motion"
        );
        let measured = race.receipt(ticks, None, 8 + seat as u64)?;
        ensure!(
            measured > 0 && measured < 100_000_000,
            "Unexpected Arena CPU time"
        );
    }
    let mut race = Race::start(root, json!({"mode":"turn"}), true)?;
    race.players[0].send(tungstenite::Message::text(r#"{"run":true,"winner_id":8}"#))?;
    race.receipt(0, Some("protocol"), 8)?;
    for (data, reason) in [
        (Socket::frame(&json!([true]))?, "protocol"),
        (
            Socket::frame(&json!({"run":"x".repeat(129)}))?,
            "input_limit",
        ),
        (
            Socket::frame(&json!({"run":false}))?.repeat(513),
            "input_limit",
        ),
    ] {
        let mut race = Race::start(root, json!({"mode":"turn"}), false)?;
        race.players[0].get_mut().write_all(&data)?;
        race.receipt(0, Some(reason), 8)?;
    }
    let race = Race::start(root, json!({"mode":"turn","wall_ms":150}), false)?;
    ensure!(
        race.receipt(0, Some("time_limit"), 8)? == 0,
        "Idle worker simulated time"
    );

    let mut race = Race::start(root, json!({"journal_bytes":4}), false)?;
    let process = &mut race.worker.peer.child;
    crate::process::signal(process, libc::SIGSTOP)?;
    super::wait_stopped(process.id())?;
    let start = Instant::now();
    let mut other = Race::start(root, json!({}), false)?;
    let finish = other.play(0, Duration::ZERO)?;
    let neighbor = start.elapsed().as_nanos();
    other.receipt(
        finish["ticks"].as_u64().context("Missing final tick")?,
        None,
        8,
    )?;
    crate::process::signal(process, libc::SIGCONT)?;
    for tick in 1..=4 {
        race.require(tick, [0, 0])?;
    }
    let elapsed = race.receipt(4, Some("memory_limit"), 8)?;
    ensure!(
        elapsed > 0 && u128::from(elapsed) < neighbor,
        "Paused worker charged wall time"
    );
    println!(
        "arena fixed=3 turn_idle=ok tickets=ok time=ok journal=ok paused_neighbor_ms={:.2}",
        neighbor as f64 / 1e6
    );
    Ok(())
}

pub fn arena(root: &Path, args: &[String]) -> Result<()> {
    let start = Instant::now();
    match args {
        [] => functional(root)?,
        [opt] if opt == "--isolation" => super::pressure::isolation(root)?,
        [opt] if opt == "--fixture" => return super::pressure::fixture(),
        _ => bail!("Usage: cargo xtask arena [--isolation]"),
    }
    ensure!(
        start.elapsed() < Duration::from_secs(30),
        "Arena drill timed out"
    );
    Ok(())
}
