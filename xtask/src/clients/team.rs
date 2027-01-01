//! Team matches, published Rust rules and durable per-seat rewards.
use super::*;
use std::sync::Barrier;
mod custom;
mod matching;
mod standard;
pub use custom::custom_rules;

fn token(account: &Value) -> Result<&str> {
    account["token"].as_str().context("Missing player token")
}
fn rpc(g: &Game, op: &str, args: Value, player: &str) -> Result<Value> {
    g.call(op, args, Some(player), 200)
}
fn add(base: &Value, fields: Value) -> Value {
    let mut merged = base.clone();
    for (name, value) in fields.as_object().expect("object fields") {
        merged[name] = value.clone();
    }
    merged
}
fn race(f: impl Fn() -> Result<Value> + Sync) -> Result<[Value; 2]> {
    let gate = Barrier::new(2);
    thread::scope(|scope| -> Result<_> {
        let first = scope.spawn(|| {
            gate.wait();
            f()
        });
        gate.wait();
        let second = f()?;
        Ok([
            first
                .join()
                .map_err(|_| anyhow::anyhow!("Concurrent team request interrupted"))??,
            second,
        ])
    })
}
fn player_group(g: &Game, size: usize) -> Result<Vec<Value>> {
    (0..size).map(|_| g.register()).collect()
}
fn confirm(g: &Game, members: &[Value], region: &str) -> Result<Value> {
    let party = rpc(g, "party.get", json!({}), token(&members[0])?)?;
    let ticket = json!({"party_id":party["party_id"],"revision":party["revision"]});
    for member in members {
        rpc(
            g,
            "party.confirm",
            add(&ticket, json!({"ready":true})),
            token(member)?,
        )?;
    }
    Ok(add(&ticket, json!({"region":region})))
}
fn prepare(g: &Game, players: &[Value], region: &str) -> Result<Value> {
    let leader = token(&players[0])?;
    let friends = |member: &Value| -> Result<()> {
        rpc(
            g,
            "friend.request",
            json!({"player_id":member["id"]}),
            leader,
        )?;
        rpc(
            g,
            "friend.accept",
            json!({"player_id":players[0]["id"]}),
            token(member)?,
        )?;
        Ok(())
    };
    if players.len() == 2 {
        friends(&players[1])?;
    }
    let key = rpc(g, "party.create", json!({"capacity":players.len()}), leader)?;
    for member in &players[1..] {
        if players.len() != 2 {
            friends(member)?;
        }
        rpc(
            g,
            "party.invite",
            add(&key, json!({"player_id":member["id"]})),
            leader,
        )?;
        rpc(g, "party.accept", key.clone(), token(member)?)?;
    }
    confirm(g, players, region)
}

struct Teams {
    players: Vec<Value>,
    tokens: Vec<String>,
    tickets: Vec<Value>,
}

impl Teams {
    fn new(g: &Game, n: usize) -> Result<Self> {
        let players = player_group(g, n * 2)?;
        let tokens = players
            .iter()
            .map(|p| token(p).map(str::to_owned))
            .collect::<Result<_>>()?;
        let tickets = players
            .as_chunks::<2>()
            .0
            .iter()
            .map(|members| prepare(g, members, "test"))
            .collect::<Result<_>>()?;
        Ok(Self {
            players,
            tokens,
            tickets,
        })
    }
    fn seats<const N: usize>(&self) -> Result<[&str; N]> {
        ensure!(self.tokens.len() == N, "Unexpected player count");
        Ok(std::array::from_fn(|i| self.tokens[i].as_str()))
    }
    fn pair(&self, g: &Game) -> Result<Value> {
        let [a, b, c, _] = self.seats()?;
        let queue = rpc(g, "team.join", self.tickets[0].clone(), a)?;
        ensure!(
            queue["state"] == "queued" && rpc(g, "team.current", json!({}), b)? == queue,
            "Party did not queue together"
        );
        let ready = rpc(g, "team.join", self.tickets[1].clone(), c)?;
        ensure!(ready["state"] == "ready", "Team match not ready");
        for token in &self.tokens {
            ensure!(
                rpc(g, "team.current", json!({}), token)? == ready,
                "Party given different match"
            );
        }
        Ok(json!({"match_id":ready["match_id"]}))
    }
    fn accept(&self, g: &Game, key: &Value) -> Result<Value> {
        let mut state = Value::Null;
        for (index, t) in self.tokens.iter().enumerate() {
            state = rpc(g, "team.ready", add(key, json!({"accept":true})), t)?;
            ensure!(
                state["state"] == if index == 3 { "playing" } else { "ready" },
                "Team readiness transition failed"
            );
            let seats = state["seats"].as_array().context("Missing seats")?;
            ensure!(
                seats.len() == 4
                    && seats
                        .iter()
                        .enumerate()
                        .all(|(i, seat)| seat["ready"] == (i <= index)),
                "Seat readiness mismatch"
            );
        }
        ensure!(
            state["board"] == json!({"scores":[0,0],"next":0}) && state["version"] == 0,
            "Unexpected initial team game"
        );
        Ok(state)
    }
}

fn movement(key: &Value, version: usize, points: usize) -> Value {
    add(key, json!({"version":version,"command":{"points":points}}))
}
fn cancel(g: &Game, queue: &Value, t: &str) -> Result<()> {
    ensure!(
        rpc(g, "team.cancel", json!({"queue_id":queue["queue_id"]}), t)?["cancelled"] == true,
        "Team cancellation failed"
    );
    Ok(())
}
pub fn team_smoke(root: &Path, env: &Env) -> Result<()> {
    let g = Game::start(&binary(root), env)?;
    let teams = Teams::new(&g, 2)?;
    let [a, b, _, _] = teams.seats()?;
    let queue = rpc(&g, "team.join", teams.tickets[0].clone(), a)?;
    cancel(&g, &queue, b)?;
    let key = teams.pair(&g)?;
    teams.accept(&g, &key)?;
    let mut state = Value::Null;
    for (i, seat) in [0, 2, 1].into_iter().enumerate() {
        state = rpc(&g, "team.move", movement(&key, i, 2), &teams.tokens[seat])?;
    }
    ensure!(
        state["state"] == "finished" && state["winner_team"] == 1,
        "Wrong team winner"
    );
    for (i, t) in teams.tokens.iter().enumerate() {
        ensure!(
            rpc(&g, "team.get", key.clone(), t)? == state
                && rpc(&g, "team.history", json!({}), t)?["items"][0]["won"] == (i < 2),
            "Inconsistent team history"
        );
    }
    g.stop()?;
    println!("Team match and both winners OK");
    Ok(())
}

pub fn team_game(root: &Path, args: &[String]) -> Result<()> {
    ensure!(args.is_empty(), "Usage: cargo xtask team-game");
    let (pg, env) = project(root, "teams")?;
    let bin = binary(root);
    standard::exercise(&bin, &env, &pg)?;
    let g = Game::start(&bin, &env)?;
    matching::measured(&g, &pg)?;
    g.stop()?;
    matching::regional(&bin, &env, &pg)?;
    pg.close()?;
    println!("Four seats, cancellation, disconnect, lost reply, restart, awards and duel OK");
    Ok(())
}
