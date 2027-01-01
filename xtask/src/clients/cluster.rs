//! Exercise regional placement, draining, handoff and fencing with real game workers.
use super::*;
use std::{
    sync::Barrier,
    time::{Duration, Instant},
};

fn eventually(mut check: impl FnMut() -> Result<bool>, message: &str) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !check()? {
        ensure!(Instant::now() < deadline, "{message}");
        thread::sleep(Duration::from_millis(25));
    }
    Ok(())
}

fn ready(g: &Game, status: u16) -> Result<()> {
    crate::game::http(
        g.port,
        b"GET /readyz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        &[status],
    )?;
    Ok(())
}

fn worker(env: &Env, name: &str, region: &str) -> Env {
    let mut config = env.clone();
    for (key, value) in [("NAME", name), ("REGION", region), ("SLOTS", "1")] {
        config.insert(format!("KELDRYON_NODE_{key}"), value.into());
    }
    config
}

fn id(response: &Value) -> Result<i64> {
    response["match_id"].as_i64().context("Missing match ID")
}
fn call(g: &Game, name: &str, body: Value, token: &str) -> Result<Value> {
    g.call(name, body, Some(token), 200)
}
fn queue(region: &str) -> Value {
    json!({"region":region,"turn_seconds":60})
}
fn drain(seconds: i32) -> Value {
    json!({"name":"first","generation":1,"seconds":seconds})
}
fn not_owner(reply: Value) -> Result<()> {
    ensure!(
        reply == json!({"error":"not_owner"}),
        "Worker should refuse the change"
    );
    Ok(())
}
fn unavailable(reply: Value) -> Result<()> {
    ensure!(
        reply == json!({"error":"region_unavailable"}),
        "Expected regional capacity refusal"
    );
    Ok(())
}

struct Placement<'a> {
    binary: &'a Path,
    env: &'a Env,
    pg: &'a Cluster,
    first: Game,
    west: Game,
    players: [Value; 4],
    tokens: [String; 4],
    lobby: Value,
}

impl Placement<'_> {
    fn sql(&self, q: &str) -> Result<String> {
        self.pg.sql_as("placement", USER, q)
    }
    fn data(&self, op: &str, body: Value, status: u16) -> Result<Value> {
        self.west.call(
            &format!("admin.{op}"),
            body,
            Some(&self.env["KELDRYON_ADMIN_TOKEN"]),
            status,
        )
    }
    fn admin(&self, op: &str, body: Value) -> Result<Value> {
        self.data(op, body, 200)
    }
    fn info(&self, name: &str) -> Result<Value> {
        let rows = self.admin("nodes", json!({}))?;
        rows["nodes"]
            .as_array()
            .context("Missing node list")?
            .iter()
            .find(|r| r["name"] == name)
            .cloned()
            .context("Missing worker")
    }
    fn lobby_in(&self, region: Value) -> Value {
        let mut lobby = self.lobby.clone();
        lobby["region"] = region;
        lobby
    }
    fn init(&mut self) -> Result<()> {
        let initial = self.info("first")?;
        let mut full = worker(self.env, "first", "east");
        full.insert("KELDRYON_PORT".into(), self.first.port.to_string());
        let rejected = output(Command::new(self.binary).env_clear().envs(full), 10)?;
        ensure!(
            !rejected.status.success()
                && String::from_utf8_lossy(&rejected.stderr).contains("bind failed")
                && self.info("first")?["node"] == initial["node"],
            "Failed bind changed a healthy worker"
        );
        ready(&self.first, 200)?;
        let [a, _, c, d] = self.tokens.each_ref().map(String::as_str);
        for (op, body) in [("admin.nodes", json!({})), ("admin.drain", drain(1))] {
            self.west.call(op, body, Some(a), 401)?;
        }
        self.data("drain", drain(-1), 400)?;
        // A single query gives every statement exactly the same statement_timestamp.
        ensure!(self.sql("BEGIN;
            UPDATE keldryon.cluster_nodes SET expires_at=statement_timestamp() WHERE name='first';
            SELECT expires_at=statement_timestamp(),alive,free FROM keldryon.cluster_capacity WHERE name='first';
            ROLLBACK;")?=="t|f|0","Worker alive on strict TTL boundary");
        let initial = self.info("first")?;
        ensure!(
            initial["alive"] == true && initial["generation"] == 1 && initial["free"] == 1,
            "Missing initial capacity"
        );
        self.renewal(&initial)?;
        let policy = self.admin(
            "limit",
            json!({"revision":0,"enabled":true,"cap_cents":1100}),
        )?;
        self.admin("reserve",json!({"revision":policy["revision"],"period":policy["period"],"request_id":"cluster","allocation":{"plan":"shared","units":2,"storage_gib":0,"egress_gib":0,"backup_gib":0,"ha":false},"expected_cents":1100}))?;
        let lobby = call(&self.first, "lobby.create", json!({"capacity":2}), c)?;
        let mut invite = lobby.clone();
        invite["account_id"] = self.players[3]["id"].clone();
        call(&self.first, "lobby.invite", invite, c)?;
        call(&self.first, "lobby.join", lobby.clone(), d)?;
        self.lobby = lobby;
        Ok(())
    }
    fn renewal(&self, worker: &Value) -> Result<()> {
        let expires = worker["expires_at"]
            .as_i64()
            .context("Missing worker expiry")?;
        eventually(
            || {
                Ok(self.info("first")?["expires_at"]
                    .as_i64()
                    .is_some_and(|v| v > expires))
            },
            "No heartbeat",
        )
    }

    fn placement(&self) -> Result<()> {
        let first = &self.first;
        let west = &self.west;
        let [a, b, c, _] = self.tokens.each_ref().map(String::as_str);
        let idle = json!({"state":"idle","match_id":null,"queue_id":null,"region":null,"turn_seconds":null,"expires_at":null});
        for region in [Value::Null, json!("EAST"), json!(""), json!("x".repeat(17))] {
            first.call("lobby.start", self.lobby_in(region), Some(c), 400)?;
        }
        unavailable(first.call("queue.join", queue("missing"), Some(a), 503)?)?;
        let current = |player: &str| call(first, "match.current", json!({}), player);
        ensure!(current(a)? == idle, "Unavailable region changed queue");
        let waiting = call(west, "queue.join", queue("east"), a)?;
        ensure!(waiting["state"] == "queued", "Player did not queue");
        let before = self.admin("statement", json!({}))?;
        let draining = self.admin("drain", drain(1))?;
        ready(first, 200)?;
        ensure!(
            draining["active"] == 0 && draining["free"] == 0,
            "Draining worker accepted a slot"
        );
        unavailable(first.call("lobby.start", self.lobby.clone(), Some(c), 503)?)?;
        unavailable(west.call("queue.join", queue("east"), Some(b), 503)?)?;
        ensure!(
            current(a)? == waiting
                && current(b)? == idle
                && self.admin("statement", json!({}))? == before,
            "Draining changed queue or statement"
        );
        ensure!(
            self.admin("drain", drain(0))?["free"] == 1,
            "Worker did not resume"
        );
        let request = |index: usize| {
            if index == 1 {
                first.call_any("lobby.start", self.lobby.clone(), Some(c), &[200, 429])
            } else {
                west.call_any("queue.join", queue("east"), Some(b), &[200, 429])
            }
        };
        let gate = Barrier::new(2);
        let results = thread::scope(|scope| -> Result<_> {
            let x = scope.spawn(|| {
                gate.wait();
                request(0)
            });
            gate.wait();
            let y = request(1)?;
            Ok([
                x.join()
                    .map_err(|_| anyhow::anyhow!("Queue race interrupted"))??,
                y,
            ])
        })?;
        let full = json!({"error":"capacity_full"});
        let loser = results
            .iter()
            .position(|r| r == &full)
            .context("Both requests took capacity")?;
        let winner = 1 - loser;
        if loser == 0 {
            ensure!(current(a)? == waiting, "Queued player lost position");
        }
        ensure!(
            self.sql("SELECT count(*) FROM keldryon.matches")? == "1"
                && self.info("first")?["active"] == 1
                && self.info("other")?["active"] == 0,
            "Incorrect regional placement"
        );
        let participant = [a, c][winner];
        let key = json!({"match_id":id(&results[winner])?});
        let route = call(west, "match.route", key.clone(), participant)?;
        ensure!(
            route["owner"] == self.info("first")?["node"]
                && route["owner"] != route["node"]
                && route["epoch"] == 1,
            "Bad initial ownership"
        );
        west.call("match.route", key.clone(), Some([a, c][loser]), 404)?;
        let decline = json!({"match_id":key["match_id"],"accept":false});
        not_owner(west.call("match.ready", decline.clone(), Some(participant), 409)?)?;
        ensure!(
            call(first, "match.ready", decline.clone(), participant)?["state"] == "declined",
            "Decline failed"
        );
        first.call("match.ready", decline, Some(participant), 409)?;
        ensure!(
            self.info("first")?["free"] == 1,
            "Decline did not release capacity"
        );
        let second = id(&request(loser)?)?;
        ensure!(self.info("first")?["free"] == 0, "Retry did not claim slot");
        self.sql(&format!(
            "UPDATE keldryon.matches SET deadline=statement_timestamp() WHERE match_id={second}"
        ))?;
        ensure!(
            call(west, "match.get", json!({"match_id":second}), [a, c][loser])?["state"]
                == "expired",
            "No match expiry"
        );
        ensure!(
            self.info("first")?["free"] == 1
                && self.admin("budget", json!({}))?["active"] == 0
                && self.admin("statement", json!({}))? == before,
            "Expired placement retained a charge"
        );
        Ok(())
    }

    fn pair(&self, west: &Game) -> Result<Value> {
        let [a, b, _, _] = self.tokens.each_ref().map(String::as_str);
        ensure!(
            call(west, "queue.join", queue("east"), a)?["state"] == "queued",
            "Missing queue"
        );
        Ok(json!({"match_id":id(&call(west,"queue.join",queue("east"),b)?)?}))
    }
    fn accept(&self, key: &Value) -> Result<()> {
        for player in &self.tokens[..2] {
            call(
                &self.first,
                "match.ready",
                json!({"match_id":key["match_id"],"accept":true}),
                player,
            )?;
        }
        Ok(())
    }
    fn drain(&self) -> Result<()> {
        let [a, b, c, _] = self.tokens.each_ref().map(String::as_str);
        let first = &self.first;
        let west = &self.west;
        let game = call(west, "lobby.start", self.lobby_in(json!("east")), c)?;
        let route = call(west, "match.route", game.clone(), c)?;
        ensure!(
            route["owner"] == self.info("first")?["node"],
            "Lobby routed outside region"
        );
        call(
            first,
            "match.ready",
            json!({"match_id":id(&game)?,"accept":false}),
            c,
        )?;
        let key = self.pair(west)?;
        let draining = self.admin("drain", drain(1))?;
        ensure!(
            draining["active"] == 1 && draining["free"] == 0,
            "Active worker lost reservation"
        );
        let unchanged = || -> Result<()> {
            ensure!(
                self.admin("drain", drain(1))?["drain_until"] == draining["drain_until"],
                "Repeated drain extended timer"
            );
            Ok(())
        };
        unchanged()?;
        eventually(
            || Ok(self.info("first")?["overdue"] == true),
            "Drain timer never elapsed",
        )?;
        unavailable(first.call("lobby.start", self.lobby.clone(), Some(c), 503)?)?;
        unchanged()?;
        self.accept(&key)?;
        let action =
            |version, take| json!({"match_id":key["match_id"],"version":version,"take":take});
        not_owner(west.call("match.move", action(0, 3), Some(a), 409)?)?;
        let mut saved = Value::Null;
        for (version, take) in [3, 2, 3, 2, 1].into_iter().enumerate() {
            saved = call(
                first,
                "match.move",
                action(version, take),
                [a, b][version % 2],
            )?;
        }
        // Force expiry between the grant and the final ownership check.
        self.sql(
            "CREATE FUNCTION expire_worker() RETURNS trigger LANGUAGE plpgsql AS $$
            BEGIN
                UPDATE keldryon.cluster_nodes SET expires_at=clock_timestamp() WHERE name='first';
                RETURN NEW;
            END $$;
            CREATE TRIGGER expire_worker AFTER INSERT ON keldryon.wallet_ledger
            FOR EACH ROW EXECUTE FUNCTION expire_worker()",
        )?;
        not_owner(first.call("match.move", action(5, 1), Some(b), 409)?)?;
        ensure!(
            call(west, "match.get", key.clone(), b)? == saved
                && self.sql("SELECT count(*) FROM keldryon.wallet_ledger")? == "0"
                && self.sql("SELECT count(*) FROM keldryon.item_grants")? == "0"
                && self.info("first")?["active"] == 1,
            "Failed fence persisted grants or move"
        );
        self.sql(
            "DROP TRIGGER expire_worker ON keldryon.wallet_ledger; DROP FUNCTION expire_worker()",
        )?;
        let done = call(first, "match.move", action(5, 1), b)?;
        ensure!(
            done["state"] == "finished" && done["winner_id"] == self.players[1]["id"],
            "Wrong winner after retry"
        );
        ensure!(
            first.call("match.move", action(5, 1), Some(b), 409)? == json!({"error":"conflict"}),
            "Move accepted twice"
        );
        crate::database::recovery::rewards(west, a, b, &[&done])?;
        ensure!(
            self.sql("SELECT count(*) FROM keldryon.wallet_ledger")? == "1",
            "Expected one award"
        );
        let idle = self.info("first")?;
        ensure!(
            idle["active"] == 0
                && idle["free"] == 0
                && idle["overdue"] == false
                && call(first, "match.route", key, a)?["owner"].is_null(),
            "Drained worker still active"
        );
        for _ in 0..2 {
            ensure!(
                self.admin("drain", drain(0))?["free"] == 1,
                "Worker not resumed"
            );
        }
        Ok(())
    }

    fn expiry(&self) -> Result<()> {
        let [a, b, _, _] = self.tokens.each_ref().map(String::as_str);
        let waiting = call(&self.west, "queue.join", queue("west"), a)?;
        let result = crate::pg::while_blocked(
            |q| self.sql(q),
            5,
            &format!(
                "PERFORM id FROM keldryon.accounts WHERE id={} FOR UPDATE;",
                self.players[0]["id"]
            ),
            "UPDATE keldryon.cluster_nodes SET expires_at=clock_timestamp() WHERE name='other';",
            || {
                self.first
                    .call_any("queue.join", queue("west"), Some(b), &[200, 503])
            },
        )?;
        unavailable(result)?;
        ensure!(
            call(&self.west, "match.current", json!({}), a)? == waiting,
            "Expiry removed a queued player"
        );
        ensure!(
            call(
                &self.west,
                "queue.cancel",
                json!({"queue_id":waiting["queue_id"]}),
                a
            )?["cancelled"]
                == true,
            "Queue did not cancel"
        );
        ensure!(
            self.info("other")?["alive"] == false,
            "Expired node still alive"
        );
        ready(&self.west, 503)
    }

    fn takeover(&mut self, plain: &Game, west: &Game) -> Result<()> {
        let [a, b, c, _] = self.tokens.each_ref().map(String::as_str);
        let key = self.pair(west)?;
        self.accept(&key)?;
        let movement = json!({"match_id":key["match_id"],"version":0,"take":3});
        let route = call(&self.first, "match.route", key.clone(), a)?;
        ensure!(
            route["node"] == route["owner"] && route["epoch"] == 1,
            "Missing initial placement"
        );
        let peer = Game::start(self.binary, &worker(self.env, "second", "east"))?;
        let busy = call(&peer, "lobby.start", self.lobby.clone(), c)?;
        ensure!(self.info("second")?["free"] == 0, "Neighbor not busy");
        self.first.signal(libc::SIGSTOP)?;
        arena::wait_stopped(self.first.pid())?;
        not_owner(peer.call("match.move", movement.clone(), Some(a), 409)?)?;
        eventually(
            || Ok(self.info("first")?["alive"] == false),
            "Stopped worker stayed active",
        )?;
        ensure!(
            self.info("first")?["free"] == 0
                && call(&peer, "match.route", key.clone(), b)?["owner"].is_null(),
            "Expired worker still owned a match"
        );
        for wrong in [plain, west, &peer] {
            not_owner(wrong.call("match.move", movement.clone(), Some(a), 409)?)?;
        }
        ensure!(
            call(&peer, "match.get", key.clone(), a)?["version"] == 0,
            "Move applied without ownership"
        );
        call(
            &peer,
            "match.ready",
            json!({"match_id":id(&busy)?,"accept":false}),
            c,
        )?;
        ensure!(
            call(&peer, "match.move", movement, a)?["version"] == 1,
            "New owner lost first move"
        );
        let takeover = call(&peer, "match.route", key.clone(), a)?;
        ensure!(
            takeover["owner"] == takeover["node"]
                && takeover["node"] != route["owner"]
                && takeover["epoch"] == 2
                && self.info("second")?["free"] == 0,
            "Unexpected takeover"
        );
        let replacement = Game::start(self.binary, &worker(self.env, "first", "east"))?;
        let fresh = self.info("first")?;
        ensure!(
            fresh["generation"] == 2 && fresh["node"] != route["node"],
            "Stale replacement"
        );
        self.first.signal(libc::SIGCONT)?;
        ready(&self.first, 503)?;
        ready(&replacement, 200)?;
        self.data("drain", drain(1), 409)?;
        self.renewal(&fresh)?;
        ensure!(
            self.info("first")?["node"] == fresh["node"] && self.info("first")?["free"] == 1,
            "Incorrect replacement capacity"
        );
        let next = json!({"match_id":key["match_id"],"version":1,"take":2});
        for wrong in [&self.first, &replacement] {
            not_owner(wrong.call("match.move", next.clone(), Some(b), 409)?)?;
        }
        ensure!(
            call(&peer, "match.move", next, b)?["version"] == 2
                && call(&peer, "match.route", key, b)?["epoch"] == 2,
            "Fence changed during replacement"
        );
        let new = call(&self.first, "lobby.start", self.lobby_in(json!("east")), c)?;
        let decline = json!({"match_id":id(&new)?,"accept":false});
        not_owner(
            self.first
                .call("match.ready", decline.clone(), Some(c), 409)?,
        )?;
        ensure!(
            call(&replacement, "match.ready", decline, c)?["state"] == "declined",
            "Fresh worker lost assignment"
        );
        replacement.stop()?;
        let stopped = self.info("first")?;
        ensure!(
            stopped["alive"] == false && stopped["generation"] == 2 && stopped["free"] == 0,
            "Fresh worker did not release its slot"
        );
        peer.stop()
    }
}

pub fn cluster(root: &Path, args: &[String]) -> Result<()> {
    ensure!(args.is_empty(), "Usage: cargo xtask cluster");
    let (pg, env) = project(root, "placement")?;
    let bin = binary(root);
    migrate(&bin, &env)?;
    let mut incomplete = env.clone();
    incomplete.insert("KELDRYON_NODE_REGION".into(), "east".into());
    let mut zero = worker(&env, "first", "east");
    zero.insert("KELDRYON_NODE_SLOTS".into(), "0".into());
    for invalid in [incomplete, worker(&env, "invalid.name", "east"), zero] {
        let rejected = output(Command::new(&bin).env_clear().envs(invalid), 10)?;
        ensure!(
            !rejected.status.success() && rejected.stdout.is_empty(),
            "Invalid worker config accepted"
        );
    }
    let plain = Game::start(&bin, &env)?;
    let first = Game::start(&bin, &worker(&env, "first", "east"))?;
    let west = Game::start(&bin, &worker(&env, "other", "west"))?;
    let players = [
        west.register()?,
        west.register()?,
        west.register()?,
        west.register()?,
    ];
    let mut tokens = [String::new(), String::new(), String::new(), String::new()];
    for (token, player) in tokens.iter_mut().zip(&players) {
        *token = player["token"]
            .as_str()
            .context("Missing player session")?
            .to_owned();
    }
    let mut test = Placement {
        binary: &bin,
        env: &env,
        pg: &pg,
        first,
        west,
        players,
        tokens,
        lobby: Value::Null,
    };
    test.init()?;
    test.placement()?;
    test.drain()?;
    test.expiry()?;
    let live = Game::start(&bin, &worker(&env, "other", "west"))?;
    test.takeover(&plain, &live)?;
    ensure!(
        test.admin("budget", json!({}))?["reserved_cents"] == 1100
            && test.sql("SELECT count(*) FROM keldryon.wallet_ledger")? == "1",
        "Changed reservation or duplicate award"
    );
    live.stop()?;
    test.west.stop()?;
    test.first.stop()?;
    plain.stop()?;
    pg.close()?;
    println!("Cluster OK for heartbeat, regional placement, drain, recovery and one award");
    Ok(())
}
