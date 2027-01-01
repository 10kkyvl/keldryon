//! Rejoin real Arena seats across lost replies, owner handoff and restart.
use super::{
    competition::{get, players, rows},
    load::relay::Socket,
    recovery::token,
};
use crate::game::Game;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

pub(crate) struct Match {
    pub id: u64,
    pub ids: [u64; 2],
    pub tokens: [String; 2],
}
impl Match {
    pub fn new(g: &Game, rules: &str) -> Result<Self> {
        Self::start(g, &players(g)?, rules)
    }
    pub fn start(g: &Game, accounts: &[Value; 2], rules: &str) -> Result<Self> {
        let [a, b] = accounts;
        let tokens = [token(a)?.to_owned(), token(b)?.to_owned()];
        let ids = [
            a["id"].as_u64().context("Missing first ID")?,
            b["id"].as_u64().context("Missing second ID")?,
        ];
        let settings = json!({"region":"test","turn_seconds":60,"ruleset":rules});
        ensure!(get(g, "queue.join", settings.clone(), &tokens[0])?["state"] == "queued");
        let id = get(g, "queue.join", settings, &tokens[1])?["match_id"]
            .as_u64()
            .context("Missing match ID")?;
        let ready = json!({"match_id":id,"accept":true});
        get(g, "match.ready", ready.clone(), &tokens[0])?;
        let state = get(g, "match.ready", ready, &tokens[1])?;
        ensure!(state["state"] == "playing" && state["version"] == 0);
        Ok(Self { id, tokens, ids })
    }
    pub fn key(&self) -> Value {
        json!({"match_id":self.id})
    }
    pub fn seat(&self, port: u16, lane: usize) -> Result<Seat> {
        Ok(Seat {
            socket: Socket::open(port, &self.tokens[lane], Some(self.id))?,
            id: self.id,
        })
    }
}

pub(crate) struct Seat {
    socket: Socket,
    id: u64,
}

impl Seat {
    pub fn send(&mut self, seq: u64, run: bool) -> Result<()> {
        self.socket
            .send(&Socket::frame(&json!({"seq":seq,"run":run}))?)
    }
    pub fn state(&mut self, expected: Value) -> Result<Value> {
        let event = self.socket.read()?;
        ensure!(
            event["event"] == "state" && event["match_id"] == self.id,
            "Unexpected Arena event"
        );
        let inputs = rows(&event, "inputs")?;
        ensure!(event["ticks"] == inputs.len());
        let mut positions = [0, 0];
        for m in inputs {
            let m = m.as_u64().context("Invalid input")?;
            ensure!(m <= 3);
            positions[0] += m & 1;
            positions[1] += m >> 1;
        }
        ensure!(event["positions"] == json!(positions));
        for (key, value) in expected.as_object().context("Expected fields required")? {
            ensure!(event.get(key) == Some(value), "Unexpected Arena {key}");
        }
        Ok(event)
    }
    fn fenced(&mut self, seq: u64) -> Result<()> {
        self.socket
            .fenced(&Socket::frame(&json!({"seq":seq,"run":true}))?)
    }
    fn disconnect(&self) -> Result<()> {
        self.socket.disconnect()
    }
}

use super::{ROLE, competition::login, projects::Projects};
use crate::{
    game::{self, Env},
    pg::Cluster,
};
use std::{
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

pub(super) struct Local<'a> {
    pub projects: Projects<'a>,
    pub env: Env,
    pub binary: PathBuf,
}
impl<'a> Local<'a> {
    pub fn new(root: &Path, cluster: &'a Cluster) -> Result<Self> {
        let projects = Projects::provision(root, cluster)?;
        let env = projects.game("first", ROLE)?;
        Ok(Self {
            projects,
            env,
            binary: game::binary(root),
        })
    }
    pub fn start(&self) -> Result<Game> {
        Game::start(&self.binary, &self.env)
    }
    fn fixed(&self) -> Result<Game> {
        let mut env = self.env.clone();
        env.insert("KELDRYON_ARENA_RESUME".into(), "fixed".into());
        Game::start(&self.binary, &env)
    }
    pub fn sql(&self, q: &str) -> Result<String> {
        self.projects.sql("first", ROLE, q)
    }
}

pub(super) fn pause(g: &mut Game, deadline: Instant) -> Result<()> {
    g.signal(libc::SIGSTOP)?;
    let pid = g.pid().try_into()?;
    loop {
        ensure!(Instant::now() < deadline, "Owner did not stop");
        let mut status = 0;
        // SAFETY: wait only on this live child and use a valid status buffer.
        let stopped = unsafe { libc::waitpid(pid, &mut status, libc::WUNTRACED | libc::WNOHANG) };
        if stopped == pid {
            ensure!(
                libc::WIFSTOPPED(status) && libc::WSTOPSIG(status) == libc::SIGSTOP,
                "Unexpected child status"
            );
            return Ok(());
        }
        ensure!(stopped == 0, "Could not observe owner stop");
        thread::sleep(Duration::from_millis(5));
    }
}

impl Match {
    pub fn pair(&self, port: u16) -> Result<(Seat, Seat, Value)> {
        let mut a = self.seat(port, 0)?;
        let mut b = self.seat(port, 1)?;
        a.state(json!({"seat":0,"ready":false}))?;
        let first = b.state(json!({"seat":1,"ready":true}))?;
        a.state(json!({"seat":0,"ready":true}))?;
        Ok((a, b, first))
    }
    pub fn no_owner(&self, peer: &Game, lane: usize) -> Result<()> {
        let end = Instant::now() + Duration::from_secs(5);
        while !get(peer, "match.route", self.key(), &self.tokens[lane])?["owner"].is_null() {
            ensure!(Instant::now() < end, "Arena takeover timed out");
            thread::sleep(Duration::from_millis(25));
        }
        Ok(())
    }
    pub(super) fn settle(
        &self,
        mut a: Seat,
        mut b: Seat,
        g: &Game,
        db: &Local<'_>,
    ) -> Result<Value> {
        let [t, u] = &self.tokens;
        let mut result = Value::Null;
        for n in 3..=11 {
            a.send(n, true)?;
            result = a.state(json!({"accepted":[n,1],"positions":[n-1,1],"terminal":n==11}))?;
        }
        ensure!(result["winner_id"] == get(g, "auth.me", json!({}), t)?["id"]);
        ensure!(result["inputs"] == json!([1, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1]));
        let mut expected = result.clone();
        expected["seat"] = 1.into();
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            let other = b.state(json!({}))?;
            if other["terminal"] == true {
                ensure!(other == expected, "Terminal state mismatch");
                break;
            }
            ensure!(Instant::now() < end, "Missing terminal update");
        }
        let mut replay = Vec::new();
        for lane in [0, 1, 0] {
            let mut seat = self.seat(g.port, lane)?;
            expected["seat"] = lane.into();
            ensure!(
                seat.state(json!({}))? == expected,
                "Terminal replay mismatch"
            );
            replay.push(seat);
        }
        ensure!(get(g, "match.get", self.key(), u)?["winner_id"] == result["winner_id"]);
        ensure!(get(g, "wallet.get", json!({}), t)? == json!({"coins":10}));
        ensure!(get(g, "wallet.get", json!({}), u)? == json!({"coins":0}));
        ensure!(
            db.sql(&format!(
                "SELECT count(*),sum(points),sum(coins) FROM keldryon.wallet_ledger
            JOIN keldryon.arena_results USING(match_id)
            JOIN keldryon.item_grants USING(match_id)
            WHERE match_id={} AND ticks=11",
                self.id
            ))? == "1|1|10"
        );
        let mut snapshot = json!({});
        for key in ["positions", "ticks", "inputs", "accepted", "held", "mode"] {
            snapshot[key] = result[key].clone();
        }
        Ok(snapshot)
    }
}

fn control(db: &Local<'_>) -> Result<Value> {
    let g = db.start()?;
    let m = Match::new(&g, "arena")?;
    let (mut a, mut b, _) = m.pair(g.port)?;
    a.send(1, true)?;
    a.state(json!({"accepted":[1,0]}))?;
    b.state(json!({"accepted":[1,0]}))?;
    b.send(1, true)?;
    b.state(json!({"accepted":[1,1]}))?;
    a.state(json!({"accepted":[1,1]}))?;
    a.send(2, false)?;
    a.state(json!({"accepted":[2,1]}))?;
    let result = m.settle(a, b, &g, db)?;
    g.stop()?;
    Ok(result)
}

fn interrupted(db: &Local<'_>) -> Result<Value> {
    let mut owner = db.start()?;
    let peer = db.fixed()?;
    let (port, target) = (owner.port, peer.port);
    let accounts = players(&peer)?;
    let mut m = Match::start(&owner, &accounts, "arena")?;
    let id = m.id;
    Socket::refuse(port, token(&peer.register()?)?, id, 404)?;
    Socket::refuse(port, "invalid", id, 401)?;
    let (mut a, mut b, first) = m.pair(port)?;
    owner.call(
        "admin.allocate",
        json!({"match_id":id,"server":"local"}),
        Some(&db.env["KELDRYON_ADMIN_TOKEN"]),
        409,
    )?;
    Socket::refuse(target, &m.tokens[0], id, 409)?;
    let deadline = format!("SELECT deadline FROM keldryon.matches WHERE match_id={id}");
    let saved = db.sql(&deadline)?;
    a.disconnect()?;
    b.state(json!({"ready":false}))?;
    b.send(1, true)?;
    b.state(json!({"ready":false,"accepted":[0,0]}))?;
    a = m.seat(port, 0)?;
    a.state(json!({"ready":true,"accepted":[0,0],"ticks":0}))?;
    b.state(json!({"ready":true}))?;
    a.send(2, true)?;
    a.state(json!({"accepted":[0,0]}))?;
    a.send(1, true)?;
    // The other seat sees the durable write. Discard the sender's reply.
    b.state(json!({"accepted":[1,0],"positions":[1,0]}))?;
    a.disconnect()?;
    b.state(json!({"ready":false}))?;
    a = m.seat(port, 0)?;
    a.state(json!({"accepted":[1,0],"ticks":1}))?;
    b.state(json!({"ready":true}))?;
    a.send(1, true)?;
    a.state(json!({"accepted":[1,0],"ticks":1}))?;
    let mut replaced = a;
    a = m.seat(port, 0)?;
    a.state(json!({"ready":true,"accepted":[1,0]}))?;
    replaced.fenced(2)?;
    let old = std::mem::replace(
        &mut m.tokens[0],
        token(&login(&owner, &accounts[0])?)?.to_owned(),
    );
    let mut fresh = m.seat(port, 0)?;
    fresh.state(json!({"accepted":[1,0],"ready":true}))?;
    a.fenced(2)?;
    Socket::refuse(port, &old, id, 401)?;
    b.send(1, true)?;
    b.state(json!({"accepted":[1,1],"positions":[1,1]}))?;
    fresh.state(json!({"accepted":[1,1]}))?;
    pause(&mut owner, Instant::now() + Duration::from_secs(5))?;
    fresh.send(2, true)?;
    m.no_owner(&peer, 1)?;
    let mut new = m.seat(target, 0)?;
    let snap = new
        .state(json!({"ready":false,"seat":0,"accepted":[1,1],"positions":[1,1],"mode":"turn"}))?;
    ensure!(
        snap["epoch"].as_u64().context("Missing new epoch")?
            > first["epoch"].as_u64().context("Missing old epoch")?
    );
    new.send(2, true)?;
    new.state(json!({"ready":false,"accepted":[1,1]}))?;
    let mut neighbor = m.seat(target, 1)?;
    neighbor.state(json!({"ready":true,"accepted":[1,1],"seat":1}))?;
    new.state(json!({"ready":true}))?;
    owner.signal(libc::SIGCONT)?;
    Socket::refuse(port, &m.tokens[0], id, 409)?;
    ensure!(
        db.sql(&deadline)? == saved,
        "Deadline changed during handoff"
    );
    // Repeat both loss boundaries under the new owner.
    new.disconnect()?;
    neighbor.state(json!({"ready":false,"accepted":[1,1]}))?;
    new = m.seat(target, 0)?;
    new.state(json!({"accepted":[1,1],"ready":true}))?;
    neighbor.state(json!({"ready":true}))?;
    new.send(2, false)?;
    neighbor.state(json!({"accepted":[2,1],"positions":[1,1]}))?;
    new.disconnect()?;
    neighbor.state(json!({"ready":false}))?;
    new = m.seat(target, 0)?;
    new.state(json!({"accepted":[2,1],"positions":[1,1],"ready":true}))?;
    new.send(2, true)?;
    new.state(json!({"accepted":[2,1],"positions":[1,1]}))?;
    let result = m.settle(new, neighbor, &peer, db)?;
    drop((a, b, fresh, replaced));
    peer.stop()?;
    owner.stop()?;
    let g = db.start()?;
    m.seat(g.port, 0)?
        .state(json!({"terminal":true,"accepted":[11,1],"positions":[10,1]}))?;
    ensure!(get(&g, "wallet.get", json!({}), &m.tokens[0])? == json!({"coins":10}));
    g.stop()?;
    Ok(result)
}

fn boundaries(db: &Local<'_>) -> Result<()> {
    let g = db.start()?;
    let port = g.port;
    let m = Match::new(&g, "sparks")?;
    Socket::refuse(port, &m.tokens[0], m.id, 409)?;
    let m = Match::new(&g, "arena")?;
    get(
        &g,
        "admin.allocate",
        json!({"match_id":m.id,"server":"local"}),
        &db.env["KELDRYON_ADMIN_TOKEN"],
    )?;
    Socket::refuse(port, &m.tokens[0], m.id, 409)?;
    let m = Match::new(&g, "arena")?;
    let id = m.id;
    let (mut a, mut b, _) = m.pair(port)?;
    get(&g, "auth.logout", json!({}), &m.tokens[0])?;
    a.fenced(1)?;
    b.state(json!({"ready":false,"ticks":0}))?;
    Socket::refuse(port, &m.tokens[0], id, 401)?;
    db.sql(&format!(
        "UPDATE keldryon.match_rules SET revision=999 WHERE match_id={id}"
    ))?;
    Socket::refuse(port, &m.tokens[1], id, 409)?;
    db.sql(&format!(
        "UPDATE keldryon.match_rules SET revision=1 WHERE match_id={id}"
    ))?;
    db.sql(&format!(
        "UPDATE keldryon.matches SET deadline=now() WHERE match_id={id}"
    ))?;
    Socket::refuse(port, &m.tokens[1], id, 410)?;
    ensure!(get(&g, "match.get", m.key(), &m.tokens[1])?["state"] == "expired");
    ensure!(get(&g, "wallet.get", json!({}), &m.tokens[1])? == json!({"coins":0}));
    let m = Match::new(&g, "arena")?;
    let mut c = m.seat(port, 0)?;
    c.state(json!({"ready":false}))?;
    db.sql(&format!(
        "UPDATE keldryon.arena_snapshots SET checksum=sha256('bad') WHERE match_id={}",
        m.id
    ))?;
    Socket::refuse(port, &m.tokens[1], m.id, 503)?;
    drop((a, b, c));
    g.stop()
}

fn expire_before_claim(db: &Local<'_>) -> Result<()> {
    let g = db.start()?;
    let accounts = players(&g)?;
    let mut m = Match::start(&g, &accounts, "arena")?;
    let (id, actor) = (m.id, m.ids[0]);
    crate::pg::while_blocked(
        |q| db.sql(q),
        5,
        &format!("PERFORM 1 FROM keldryon.matches WHERE match_id={id} FOR UPDATE;"),
        &format!(
            "UPDATE keldryon.sessions SET expires_at=clock_timestamp() WHERE account_id={actor};"
        ),
        || {
            Socket::refuse(g.port, &m.tokens[0], id, 401)?;
            Ok(Value::Null)
        },
    )?;
    ensure!(
        db.sql(&format!(
            "SELECT dispatched, s.body IS NULL FROM keldryon.match_rules
            LEFT JOIN keldryon.arena_snapshots s USING(match_id) WHERE match_id={id}"
        ))? == "f|t"
    );
    m.tokens[0] = token(&login(&g, &accounts[0])?)?.to_owned();
    let (a, b, first) = m.pair(g.port)?;
    ensure!(first["accepted"] == json!([0, 0]));
    drop((a, b));
    g.stop()
}

fn fixed(db: &Local<'_>) -> Result<()> {
    let g = db.fixed()?;
    let m = Match::new(&g, "arena")?;
    let (mut a, mut b, first) = m.pair(g.port)?;
    ensure!(first["mode"] == "fixed");
    a.send(1, true)?;
    let limit = Instant::now() + Duration::from_secs(8);
    loop {
        let state = a.state(json!({}))?;
        if state["held"][0] == true {
            break;
        }
        ensure!(state["terminal"] == false && Instant::now() < limit);
    }
    a.disconnect()?;
    let paused = loop {
        let event = b.state(json!({}))?;
        if event["ready"] == false {
            break event;
        }
        ensure!(Instant::now() < limit, "Missing pause");
    };
    ensure!(paused["terminal"] == false && paused["accepted"] == json!([1, 0]));
    thread::sleep(Duration::from_millis(250));
    let mut restored = m.seat(g.port, 0)?;
    restored.state(json!({"ready":true,"held":[true,false],"inputs":paused["inputs"]}))?;
    let result = loop {
        let state = restored.state(json!({}))?;
        if state["terminal"] == true {
            break state;
        }
        ensure!(Instant::now() < limit, "Missing fixed-clock finish");
    };
    let inputs = rows(&result, "inputs")?;
    ensure!(
        result["positions"] == json!([10, 0])
            && inputs.len() >= 10
            && inputs.iter().rev().take(10).all(|m| m == 1)
    );
    ensure!(get(&g, "wallet.get", json!({}), &m.tokens[0])? == json!({"coins":10}));
    drop((a, b, restored));
    g.stop()
}

pub fn arena_rejoin(root: &Path, args: &[String]) -> Result<()> {
    ensure!(args.is_empty(), "Usage: cargo xtask arena-rejoin");
    let cluster = Cluster::new()?;
    let mut db = Local::new(root, &cluster)?;
    let g = db.start()?;
    let m = Match::new(&g, "arena")?;
    Socket::refuse(g.port, &m.tokens[0], m.id, 404)?;
    g.stop()?;
    db.env.insert("KELDRYON_ARENA_RESUME".into(), "1".into());
    let reference = control(&db)?;
    ensure!(
        interrupted(&db)? == reference,
        "Rejoined result differs from uninterrupted race"
    );
    boundaries(&db)?;
    expire_before_claim(&db)?;
    fixed(&db)?;
    drop(db);
    cluster.close()?;
    println!("Arena rejoin OK, both clocks, fenced takeover and one award");
    Ok(())
}
