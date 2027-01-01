//! Opt-in API-hosted Arena. Each socket owns exactly one seat generation.
//! A complete checkpoint and the award commit before any state reaches the wire.
use super::{Api, ApiError, auth, economy, game, lease};
use crate::{
    arena::simulation::{CATCH_UP, MAX_TICKS, Race, STEP},
    server::{Reply, response},
};
use deadpool_postgres::Transaction;
use futures_util::{SinkExt, StreamExt};
use hyper::{HeaderMap, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use tokio::{
    net::TcpStream,
    time::{MissedTickBehavior, interval, timeout},
};
use tokio_postgres::{Statement, types::Type};
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};

const IO: Duration = Duration::from_millis(500);
const DB: Duration = Duration::from_millis(1600);
const PRESENCE_MS: i64 = 1500;
const STEP_MS: i64 = STEP.as_millis() as i64;

fn denied() -> ApiError {
    ApiError::new(401, "unauthorized")
}
fn unsupported() -> ApiError {
    ApiError::new(409, "unsupported")
}
fn expired() -> ApiError {
    ApiError::new(410, "expired")
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Command {
    seq: u16,
    run: bool,
}

enum Action {
    Join,
    Poll,
    Command(Command),
    Leave,
}

pub(crate) struct Seat {
    api: Api,
    id: i64,
    actor: i64,
    session: i64,
    epoch: i64,
    generation: u32,
    state: Value,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    format: u8,
    id: i64,
    players: [i64; 2],
    epoch: i64,
    sessions: [i64; 2],
    generations: [u32; 2],
    until_ms: [i64; 2],
    started: bool,
    fixed: bool,
    next_ms: i64,
    held: [bool; 2],
    accepted: [u16; 2],
    inputs: Vec<u8>,
    simulation_ns: i64,
}

struct Queries {
    save: Statement,
    load: Statement,
    session: Statement,
    clock: Statement,
    deadline: Statement,
    start: Statement,
}

impl Queries {
    // Prepare in one pipeline before taking the game lock. Only the SQL is
    // cached on the connection. Every check runs in the current transaction.
    async fn prepare(conn: &deadpool_postgres::Client) -> Result<Self, ApiError> {
        let (save, load, session, clock, deadline, start) = tokio::try_join!(
            conn.prepare_cached("INSERT INTO keldryon.arena_snapshots(match_id,body,checksum)
            VALUES ($1,$2,sha256(convert_to(($2::jsonb)::text,'UTF8')))
            ON CONFLICT(match_id) DO UPDATE SET body=excluded.body,checksum=excluded.checksum"),
            conn.prepare_cached("SELECT first_id,second_id,state,ruleset,revision,dispatched,
            s.body,s.checksum=sha256(convert_to(s.body::text,'UTF8')),m.winner_id
            FROM keldryon.match_state m JOIN keldryon.match_rules USING(match_id)
            LEFT JOIN keldryon.arena_snapshots s USING(match_id)
            WHERE match_id=$1 AND $2 IN (first_id,second_id) FOR UPDATE OF m"),
            conn.prepare_cached("SELECT 1 FROM keldryon.sessions WHERE id=$1 AND account_id=$2
            AND expires_at>clock_timestamp()"),
            conn.prepare_cached("SELECT floor(extract(epoch FROM clock_timestamp())*1000)::bigint,
            EXISTS (SELECT FROM keldryon.sessions s JOIN keldryon.accounts a ON s.account_id=a.id
                WHERE s.id=$1 AND a.id=$2 AND NOT a.disabled AND s.expires_at>clock_timestamp())"),
            conn.prepare_cached("SELECT 1 FROM keldryon.matches WHERE match_id=$1 AND deadline>clock_timestamp()"),
            conn.prepare_cached("UPDATE keldryon.matches SET deadline=date_trunc('milliseconds',clock_timestamp())
                    + interval '25 seconds' WHERE match_id=$1 AND deadline>clock_timestamp() RETURNING 1"),

        )?;
        Ok(Self {
            save,
            load,
            session,
            clock,
            deadline,
            start,
        })
    }
}

impl Snapshot {
    fn new(id: i64, players: [i64; 2], fixed: bool) -> Self {
        Self {
            format: 1,
            id,
            players,
            epoch: 0,
            sessions: [0; 2],
            generations: [0; 2],
            until_ms: [0; 2],
            started: false,
            fixed,
            next_ms: 0,
            held: [false; 2],
            accepted: [0; 2],
            inputs: vec![],
            simulation_ns: 0,
        }
    }

    fn replay(&self, id: i64, players: [i64; 2]) -> Result<Race, ApiError> {
        if self.format != 1
            || self.id != id
            || self.players != players
            || self.inputs.len() > MAX_TICKS
            || self.accepted.iter().any(|&n| n > 512)
            || !(0..=12_000_000_000).contains(&self.simulation_ns)
            || (!self.fixed && self.held != [false; 2])
        {
            return Err(ApiError::unavailable());
        }
        let mut race = Race::default();
        for &mask in &self.inputs {
            if race.finished() || mask > 3 || (!self.fixed && !matches!(mask, 1 | 2)) {
                return Err(ApiError::unavailable());
            }
            race.step(mask);
        }
        Ok(race)
    }

    fn ready(&self, now: i64) -> bool {
        self.until_ms.iter().all(|&t| t > now)
    }

    // Preserve held input, but never charge a missing player for elapsed time.
    fn advance(&mut self, race: &mut Race, now: i64, seat: usize, action: &Action) {
        let before = Instant::now();
        if self.fixed {
            let mask = u8::from(self.held[0]) | (u8::from(self.held[1]) << 1);
            for _ in 0..CATCH_UP {
                if self.next_ms > now || race.finished() || race.inputs.len() == MAX_TICKS {
                    break;
                }
                race.step(mask);
                self.next_ms += STEP_MS;
            }
            if self.next_ms <= now {
                self.next_ms = now + STEP_MS;
            }
        }
        if let Action::Command(command) = action
            && !race.finished()
            && race.inputs.len() < MAX_TICKS
            && command.seq == self.accepted[seat] + 1
            && command.seq <= 512
        {
            self.accepted[seat] = command.seq;
            if self.fixed {
                self.held[seat] = command.run;
            } else if command.run {
                race.step(1 << seat);
            }
        }
        if race.inputs.len() != self.inputs.len() {
            self.simulation_ns += before.elapsed().as_nanos() as i64;
            self.inputs.clone_from(&race.inputs);
        }
    }

    fn event(&self, seat: usize, race: &Race, now: i64) -> Value {
        let terminal = race.finished() || race.inputs.len() == MAX_TICKS;
        json!({
            "event":"state", "match_id":self.id, "seat":seat, "epoch":self.epoch,
            "mode":if self.fixed {"fixed"} else {"turn"},
            "accepted":self.accepted,"held":self.held,"ready":!terminal && self.ready(now),
            "positions":race.positions,"ticks":self.inputs.len(),"inputs":self.inputs,
            "winner_id":race.winner().map(|i| self.players[i]), "terminal":terminal
        })
    }

    async fn save(&self, tx: &Transaction<'_>, queries: &Queries) -> Result<(), ApiError> {
        let body = serde_json::to_value(self).map_err(|_| ApiError::unavailable())?;
        tx.execute(&queries.save, &[&self.id, &body]).await?;
        Ok(())
    }
}

fn one<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}

pub(crate) async fn join(api: &Api, headers: &HeaderMap, limited: bool) -> Result<Seat, Reply> {
    let admit = async {
        let id = one(headers, "x-keldryon-match")
            .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|s| s.parse().ok())
            .filter(|n| (1..=9_007_199_254_740_991).contains(n))
            .ok_or_else(ApiError::bad)?;
        let token = one(headers, "authorization")
            .and_then(|s| s.strip_prefix("Bearer "))
            .ok_or_else(denied)?;
        if limited {
            api.admit("arena.join", Some(token)).await?;
        }
        let mut seat = Seat {
            api: api.clone(),
            id,
            actor: 0,
            session: 0,
            epoch: 0,
            generation: 0,
            state: Value::Null,
        };
        seat.update(Action::Join, Some(token)).await?;
        Ok::<_, ApiError>(seat)
    };
    timeout(DB, admit)
        .await
        .unwrap_or_else(|_| Err(ApiError::unavailable()))
        .map_err(|e| {
            response(
                StatusCode::from_u16(e.status).unwrap_or(StatusCode::SERVICE_UNAVAILABLE),
                e.code,
            )
        })
}

impl Seat {
    async fn update(&mut self, action: Action, token: Option<&str>) -> Result<(), ApiError> {
        let mut conn = self
            .api
            .pool
            .get()
            .await
            .map_err(|_| ApiError::unavailable())?;
        let queries = Queries::prepare(&conn).await?;
        let tx = conn.transaction().await?;
        tx.batch_execute(
            "SET LOCAL statement_timeout='900ms';
            SET LOCAL lock_timeout='600ms';
            SET LOCAL idle_in_transaction_session_timeout='1s'",
        )
        .await?;
        if let Some(token) = token {
            (self.actor, self.session) = auth::seat_identity(&tx, token).await?;
        } else {
            tx.query_typed_opt(
                "SELECT 1 FROM keldryon.accounts WHERE id=$1 AND NOT disabled FOR KEY SHARE",
                &[(&self.actor, Type::INT8)],
            )
            .await?
            .ok_or_else(denied)?;
        }
        game::lock(&tx).await?;
        let row = tx
            .query_opt(&queries.load, &[&self.id, &self.actor])
            .await?
            .ok_or_else(ApiError::missing)?;
        let players = [row.try_get(0)?, row.try_get(1)?];
        let lane = usize::from(players[1] == self.actor);
        let state: &str = row.try_get(2)?;
        if row.try_get::<_, &str>(3)? != "arena" || row.try_get::<_, i32>(4)? != 1 {
            return Err(unsupported());
        }
        let dispatched: bool = row.try_get(5)?;
        let mut snap = if let Some(body) = row.try_get::<_, Option<Value>>(6)? {
            if !dispatched || !row.try_get::<_, bool>(7)? {
                return Err(ApiError::unavailable());
            }
            serde_json::from_value(body).map_err(|_| ApiError::unavailable())?
        } else {
            if dispatched || !matches!(action, Action::Join) {
                return Err(unsupported());
            }
            let fixed = self.api.arena_resume.ok_or_else(ApiError::missing)?;
            Snapshot::new(self.id, players, fixed)
        };
        let mut race = snap.replay(self.id, players)?;
        if !matches!(action, Action::Join)
            && (self.epoch != snap.epoch
                || self.generation != snap.generations[lane]
                || self.session != snap.sessions[lane])
        {
            return Err(denied());
        }
        let terminal = race.finished() || race.inputs.len() == MAX_TICKS;
        if terminal {
            if row.try_get::<_, Option<i64>>(8)? != race.winner().map(|i| players[i])
                || !matches!(state, "finished" | "expired")
            {
                return Err(ApiError::unavailable());
            }
            self.state = snap.event(lane, &race, 0);
        } else {
            if state == "expired" {
                return Err(expired());
            }
            if state != "playing" {
                return Err(ApiError::conflict());
            }
            if self.session < snap.sessions[lane] {
                return Err(denied());
            }
            if !dispatched {
                tx.query_typed_opt(
                    "UPDATE keldryon.match_rules SET dispatched=true
                    WHERE match_id=$1 AND NOT dispatched RETURNING 1",
                    &[(&self.id, Type::INT8)],
                )
                .await?
                .ok_or_else(ApiError::conflict)?;
            }
            self.transition(&tx, &queries, &mut snap, &mut race, lane, action)
                .await?;
        }
        tx.query_opt(&queries.session, &[&self.session, &self.actor])
            .await?
            .ok_or_else(denied)?;
        if !terminal {
            lease::verify(&tx, self.id, &self.api.node, self.epoch).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    async fn transition(
        &mut self,
        tx: &Transaction<'_>,
        queries: &Queries,
        snap: &mut Snapshot,
        race: &mut Race,
        lane: usize,
        action: Action,
    ) -> Result<(), ApiError> {
        let epoch = lease::acquire(tx, self.actor, self.id, &self.api.node).await?;
        if epoch != snap.epoch {
            // A surviving connection may never reclaim the match after a lease gap.
            if !matches!(action, Action::Join) {
                return Err(ApiError::new(409, "not_owner"));
            }
            snap.epoch = epoch;
            snap.until_ms = [0; 2];
        }
        let other = 1 - lane;
        let clock = tx
            .query_one(
                &queries.clock,
                &[&snap.sessions[other], &snap.players[other]],
            )
            .await?;
        let now: i64 = clock.try_get(0)?;
        if !clock.try_get::<_, bool>(1)? {
            snap.until_ms[other] = 0;
        }
        let active = snap.ready(now);
        if matches!(action, Action::Join) {
            snap.generations[lane] = snap.generations[lane]
                .checked_add(1)
                .ok_or_else(ApiError::conflict)?;
            snap.sessions[lane] = self.session;
        } else if snap.until_ms[lane] <= now {
            return Err(denied());
        }
        snap.until_ms[lane] = if matches!(action, Action::Leave) {
            0
        } else {
            now + PRESENCE_MS
        };
        if snap.ready(now) {
            if !active {
                snap.next_ms = now + STEP_MS;
            }
            if !snap.started {
                tx.query_opt(&queries.start, &[&self.id])
                    .await?
                    .ok_or_else(expired)?;
                snap.started = true;
            }
            snap.advance(race, now, lane, &action);
        }
        self.epoch = epoch;
        self.generation = snap.generations[lane];
        self.state = snap.event(lane, race, now);
        snap.save(tx, queries).await?;
        if let Some(winner) = race.winner() {
            let winner = snap.players[winner];
            let ticks = race.inputs.len() as i32;
            tx.execute(
                "INSERT INTO keldryon.arena_results(match_id,winner_id,ticks,simulation_ns)
                VALUES($1,$2,$3,$4)",
                &[&self.id, &winner, &ticks, &snap.simulation_ns],
            )
            .await?;
            economy::award(tx, winner, self.id).await?;
            tx.query_opt(
                "UPDATE keldryon.matches SET remaining=0,winner_id=$2,deadline=NULL
                WHERE match_id=$1 AND deadline>clock_timestamp() RETURNING 1",
                &[&self.id, &winner],
            )
            .await?
            .ok_or_else(expired)?;
        } else if race.finished() || race.inputs.len() == MAX_TICKS {
            // Match state has no draw winner. Release its slot and retain the terminal frame.
            tx.query_opt(
                "UPDATE keldryon.matches SET deadline=clock_timestamp()
                WHERE match_id=$1 AND deadline>clock_timestamp() RETURNING 1",
                &[&self.id],
            )
            .await?
            .ok_or_else(expired)?;
        } else {
            tx.query_opt(&queries.deadline, &[&self.id])
                .await?
                .ok_or_else(expired)?;
        }
        Ok(())
    }

    pub(crate) async fn play(mut self, mut socket: WebSocketStream<TcpStream>) {
        let fixed = self.state["mode"] == "fixed";
        let mut poll = interval(if fixed {
            STEP
        } else {
            Duration::from_millis(200)
        });
        poll.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut send = true;
        let mut frames = 0;
        loop {
            if send
                && !matches!(
                    timeout(IO, socket.send(Message::text(self.state.to_string()))).await,
                    Ok(Ok(()))
                )
            {
                break;
            }
            if self.state["terminal"] == true {
                // Godot drops unread frames at EOF. Give it one bounded interval
                // to consume the result and close, ignoring any in-flight input.
                let _ = timeout(IO, async {
                    while frames < 512 {
                        match socket.next().await {
                            Some(Ok(Message::Close(_))) => {
                                let _ = socket.flush().await;
                                break;
                            }
                            Some(Ok(_)) => frames += 1,
                            _ => break,
                        }
                    }
                })
                .await;
                return;
            }
            let action = tokio::select! {
                _ = poll.tick() => Action::Poll,
                message = socket.next() => {
                    frames += 1;
                    if frames > 512 { break; }
                    match message {
                        Some(Ok(Message::Text(data))) if data.len()<=128 && data.trim_start().starts_with('{') => {
                            let Ok(cmd) = serde_json::from_str(&data) else {break};
                            Action::Command(cmd)
                        }
                        Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                        _ => break
                    }
                }
            };
            let previous = self.state.clone();
            let command = matches!(action, Action::Command(_));
            if !matches!(timeout(DB, self.update(action, None)).await, Ok(Ok(()))) {
                let _ = timeout(IO, socket.close(None)).await;
                return;
            }
            send = command || previous != self.state;
        }
        // A failed upgrade, cancellation or database outage falls back to bounded presence.
        let _ = timeout(DB, self.update(Action::Leave, None)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_replay_catches_up_only_to_the_first_terminal_tick() {
        let mut saved = Snapshot::new(3, [4, 5], true);
        saved.started = true;
        saved.accepted = [1, 1];
        saved.held = [true, true];
        saved.inputs = vec![3; 8];
        saved.next_ms = 1000;
        let mut race = saved.replay(3, [4, 5]).unwrap();
        let command = Action::Command(Command { seq: 2, run: false });
        saved.advance(&mut race, 5000, 0, &command);
        assert_eq!(race.positions, [10, 10]);
        assert_eq!(saved.inputs, vec![3; 10]);
        assert_eq!(saved.accepted, [1, 1]);
        assert_eq!(saved.event(0, &race, 5000)["terminal"], true);
        assert_eq!(saved.event(0, &race, 5000)["winner_id"], Value::Null);
        saved.inputs.push(0);
        assert!(saved.replay(3, [4, 5]).is_err());
    }

    #[test]
    fn fixed_idle_journal_stops_at_240_without_a_winner() {
        let mut saved = Snapshot::new(3, [4, 5], true);
        saved.started = true;
        saved.next_ms = 1000;
        saved.inputs = vec![0; 230];
        let mut race = saved.replay(3, [4, 5]).unwrap();
        for (now, ticks) in [(2000, 234), (2049, 234), (3000, 238), (4000, 240)] {
            saved.advance(&mut race, now, 1, &Action::Poll);
            let state = saved.event(1, &race, now);
            assert_eq!(state["ticks"], ticks);
            assert_eq!(state["terminal"], ticks == 240);
            assert_eq!(state["winner_id"], Value::Null);
        }
    }
}
