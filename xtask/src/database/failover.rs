//! Exercise interrupted writes, lease transfer and both sides of COMMIT.
use super::{
    ROLE,
    arena_rejoin::pause,
    competition::{get, players},
    create_game, game_env, new_cluster,
    pg_link::{Link, MATCH_UPDATE, private_link},
    projects::race,
    recovery::{begin, rewards, token},
};
use crate::{
    game::{self, Game},
    pg::Cluster,
};
use anyhow::{Context, Result, anyhow, ensure};
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

const TTL_MS: u64 = 2000;
const LIMIT: Duration = Duration::from_secs(5);
static CANCELLED: AtomicBool = AtomicBool::new(false);

extern "C" fn interrupt(_: libc::c_int) {
    CANCELLED.store(true, Ordering::Relaxed);
}
fn check() -> Result<()> {
    ensure!(
        !CANCELLED.load(Ordering::Relaxed),
        "Failover drill interrupted"
    );
    Ok(())
}

struct Database<'a> {
    cluster: &'a Cluster,
    name: &'a str,
}
impl Database<'_> {
    fn sql(&self, q: &str) -> Result<String> {
        self.cluster.sql_as(self.name, ROLE, q)
    }
    fn clock(&self) -> Result<u64> {
        Ok(self
            .sql("SELECT floor(extract(epoch FROM clock_timestamp()) * 1000)")?
            .parse()?)
    }
    fn check_lease(&self, route: &Value, before: u64) -> Result<()> {
        let expiry = number(route, "expires_at")?;
        ensure!(
            (before + TTL_MS..=self.clock()? + TTL_MS).contains(&expiry),
            "Expected a 2 s lease"
        );
        Ok(())
    }
    fn expired(
        &self,
        peer: &Game,
        key: &Value,
        t: &str,
        route: &Value,
        start: Instant,
    ) -> Result<(Value, Duration)> {
        loop {
            check()?;
            ensure!(start.elapsed() < LIMIT, "Lease did not expire in time");
            let current = get(peer, "match.route", key.clone(), t)?;
            if current["owner"].is_null() {
                let elapsed = start.elapsed();
                let mut expected = route.clone();
                expected["owner"] = Value::Null;
                expected["expires_at"] = Value::Null;
                ensure!(current == expected && self.clock()? >= number(route, "expires_at")?);
                return Ok((current, elapsed));
            }
            ensure!(current == *route, "Route changed before expiry");
            thread::sleep(Duration::from_millis(25));
        }
    }
}

fn number(v: &Value, k: &str) -> Result<u64> {
    v[k].as_u64().with_context(|| format!("Missing {k}"))
}
fn pair(g: &Game) -> Result<[String; 2]> {
    let [a, b] = players(g)?;
    Ok([token(&a)?.to_owned(), token(&b)?.to_owned()])
}
fn remote_route(route: &Value, node: &Value) -> Value {
    let mut copy = route.clone();
    copy["node"] = node.clone();
    copy
}
fn conflict(g: &Game, body: &Value, t: &str, cause: &str) -> Result<()> {
    ensure!(g.call("match.move", body.clone(), Some(t), 409)? == json!({"error":cause}));
    Ok(())
}

fn contest(left: Game, right: Game, tokens: &[String; 2]) -> Result<(Game, Game, Value)> {
    let [a, b] = tokens;
    let rule = json!({"region":"local","turn_seconds":300});
    ensure!(get(&left, "queue.join", rule.clone(), a)?["state"] == "queued");
    let id = get(&left, "queue.join", rule, b)?["match_id"].clone();
    let key = json!({"match_id":id});
    let ready = json!({"match_id":id,"accept":true});
    let nodes = [&left, &right];
    let results = race(2, |i| {
        nodes[i].call_any("match.ready", ready.clone(), Some(&tokens[i]), &[200, 409])
    })?;
    let rejected = json!({"error":"not_owner"});
    let loser = results
        .iter()
        .position(|x| x == &rejected)
        .context("Expected one exclusive owner")?;
    let winner = 1 - loser;
    let one = &results[winner];
    ensure!(
        one["state"] == "ready"
            && one["first_ready"] == (winner == 0)
            && one["second_ready"] == (winner == 1)
    );
    let (owner, peer) = if winner == 0 {
        (left, right)
    } else {
        (right, left)
    };
    let route = get(&owner, "match.route", key.clone(), a)?;
    ensure!(route["node"] == route["owner"] && route["epoch"] == 1);
    let remote = get(&peer, "match.route", key, b)?;
    ensure!(remote["node"] != route["node"] && remote == remote_route(&route, &remote["node"]));
    let playing = get(&owner, "match.ready", ready, &tokens[loser])?;
    ensure!(playing["state"] == "playing" && playing["version"] == 0);
    Ok((owner, peer, playing))
}

enum Fault<'a> {
    Pause(&'a [String; 2]),
    Kill,
}

fn takeover(
    db: &Database<'_>,
    mut owner: Game,
    peer: &Game,
    state: Value,
    tokens: &[String; 2],
    fault: Fault<'_>,
) -> Result<(Option<Game>, Value)> {
    let [a, b] = tokens;
    let (epoch, label) = match fault {
        Fault::Pause(_) => (1, "SIGSTOP"),
        Fault::Kill => (2, "SIGKILL"),
    };
    let id = number(&state, "match_id")?;
    let key = json!({"match_id":id});
    let version = number(&state, "version")?;
    let before = db.clock()?;
    let saved = get(
        &owner,
        "match.move",
        json!({"match_id":id,"version":version,"take":3}),
        a,
    )?;
    ensure!(saved["version"] == version + 1 && saved["last_take"] == 3);
    ensure!(number(&saved, "remaining")? + 3 == number(&state, "remaining")?);
    let route = get(&owner, "match.route", key.clone(), a)?;
    ensure!(route["owner"] == route["node"] && route["epoch"] == epoch);
    db.check_lease(&route, before)?;
    let next = json!({"match_id":id,"version":version+1,"take":2});
    check()?;
    let start = Instant::now();
    let mut source = match fault {
        Fault::Pause(_) => {
            pause(&mut owner, start + LIMIT)?;
            Some(owner)
        }
        Fault::Kill => {
            owner.kill()?;
            None
        }
    };
    let remote = get(peer, "match.route", key.clone(), b)?;
    ensure!(remote == remote_route(&route, &remote["node"]) && remote["node"] != route["owner"]);
    conflict(peer, &next, b, "not_owner")?;
    if let Fault::Pause([c, d]) = fault {
        let other = begin(peer, c, d)?;
        let other_key = json!({"match_id":other["match_id"]});
        ensure!(other_key != key);
        let other_route = get(peer, "match.route", other_key, c)?;
        ensure!(other_route["owner"] == remote["node"] && other_route["epoch"] == 1);
        ensure!(get(peer, "match.route", key.clone(), a)? == remote);
    }
    let (_, expired) = db.expired(peer, &key, b, &remote, start)?;
    ensure!(
        get(peer, "match.get", key.clone(), a)? == saved,
        "Acknowledged state lost"
    );
    let resumed = get(peer, "match.move", next, b)?;
    let elapsed = start.elapsed();
    ensure!(elapsed <= LIMIT, "Recovery exceeded 5 s");
    ensure!(
        resumed["version"] == version + 2
            && number(&resumed, "remaining")? + 2 == number(&saved, "remaining")?
    );
    let acquired = get(peer, "match.route", key.clone(), b)?;
    ensure!(acquired["owner"] == remote["node"] && acquired["epoch"] == epoch + 1);
    if let Some(old) = &mut source {
        old.signal(libc::SIGCONT)?;
        ensure!(
            get(old, "match.route", key.clone(), a)? == remote_route(&acquired, &route["node"])
        );
        conflict(
            old,
            &json!({"match_id":id,"version":version+2,"take":3}),
            a,
            "not_owner",
        )?;
        ensure!(get(old, "match.get", key.clone(), a)? == resumed);
        ensure!(get(peer, "match.route", key, a)? == acquired);
    }
    println!(
        "{label} expiry={:.3}s recovery={:.3}s epoch={epoch}->{} acknowledged_moves_lost=0",
        expired.as_secs_f64(),
        elapsed.as_secs_f64(),
        epoch + 1
    );
    Ok((source, resumed))
}

fn stalled_write(db: &Database<'_>, owner: &mut Game, peer: &Game) -> Result<()> {
    let [a, b] = pair(owner)?;
    let saved = begin(owner, &a, &b)?;
    let id = number(&saved, "match_id")?;
    let key = json!({"match_id":id});
    let turn = json!({"match_id":id,"version":saved["version"],"take":2});
    // Observe the actual trigger wait before stopping the writer.
    db.sql(
        "CREATE FUNCTION pause_turn() RETURNS trigger LANGUAGE plpgsql AS $$
        BEGIN PERFORM pg_sleep(0.8); RETURN NEW; END $$;
        CREATE TRIGGER pause_turn AFTER UPDATE ON keldryon.matches
        FOR EACH ROW EXECUTE FUNCTION pause_turn()",
    )?;
    let port = owner.port;
    thread::scope(|scope| {
        let pending =
            scope.spawn(|| game::call_at(port, "match.move", turn.clone(), Some(&b), 503));
        let deadline = Instant::now() + Duration::from_secs(3);
        let pid = loop {
            check()?;
            let pid=db.sql("SELECT pid FROM pg_stat_activity WHERE datname=current_database() AND wait_event='PgSleep'")?;
            if !pid.is_empty() {
                break pid.parse::<u32>()?;
            }
            ensure!(
                !pending.is_finished() && Instant::now() < deadline,
                "Missed update"
            );
            thread::sleep(Duration::from_millis(10));
        };
        let start = Instant::now();
        pause(owner, start + LIMIT)?;
        let result = (|| -> Result<_> {
            ensure!(get(peer, "match.get", key.clone(), &b)? == saved);
            let mut idle = false;
            loop {
                check()?;
                let state = db.sql(&format!(
                    "SELECT state FROM pg_stat_activity WHERE pid={pid}"
                ))?;
                if state.is_empty() {
                    break;
                }
                idle |= state == "idle in transaction";
                ensure!(
                    start.elapsed() < Duration::from_secs(3),
                    "Stalled transaction still holds locks"
                );
                thread::sleep(Duration::from_millis(25));
            }
            ensure!(idle, "Missed open transaction");
            db.sql("DROP TRIGGER pause_turn ON keldryon.matches")?;
            while !get(peer, "match.route", key.clone(), &b)?["owner"].is_null() {
                check()?;
                ensure!(start.elapsed() < LIMIT);
                thread::sleep(Duration::from_millis(25));
            }
            ensure!(get(peer, "match.get", key.clone(), &b)? == saved);
            let resumed = get(peer, "match.move", turn.clone(), &b)?;
            let elapsed = start.elapsed();
            ensure!(elapsed <= LIMIT && resumed["version"] == number(&saved, "version")? + 1);
            ensure!(number(&resumed, "remaining")? + 2 == number(&saved, "remaining")?);
            ensure!(get(peer, "match.route", key.clone(), &b)?["epoch"] == 2);
            Ok((resumed, elapsed))
        })();
        owner.signal(libc::SIGCONT)?;
        let (resumed, elapsed) = result?;
        ensure!(
            pending.join().map_err(|_| anyhow!("Writer aborted"))??
                == json!({"error":"unavailable"})
        );
        ensure!(get(owner, "match.get", key.clone(), &b)? == resumed);
        println!(
            "In-flight pause recovery={:.3}s uncommitted_turns=0",
            elapsed.as_secs_f64()
        );
        Ok(())
    })
}

fn readiness(g: &Game, status: u16) -> Result<()> {
    let (_, bytes) = game::http(
        g.port,
        b"GET /readyz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        &[status],
    )?;
    if status == 200 {
        ensure!(bytes == b"ok\n");
    } else {
        ensure!(serde_json::from_slice::<Value>(&bytes)? == json!({"error":"unavailable"}));
    }
    Ok(())
}

fn database_cut(
    db: &Database<'_>,
    owner: &Game,
    peer: &Game,
    control: &Game,
    link: &Link,
) -> Result<()> {
    let [a, b] = pair(owner)?;
    let [c, d] = pair(owner)?;
    // A settled game has no legal next turn. Keep another game open on the
    // same owner to exercise stale writes for both cut positions.
    let active = begin(owner, &c, &d)?;
    let active_id = number(&active, "match_id")?;
    let live = json!({"match_id":active_id});
    let mut saved = begin(owner, &a, &b)?;
    let id = number(&saved, "match_id")?;
    let key = json!({"match_id":id});
    let before = db.clock()?;
    for (version, take) in (1..).zip([2, 3, 2, 1]) {
        saved = get(
            owner,
            "match.move",
            json!({"match_id":id,"version":version,"take":take}),
            if version % 2 == 1 { &b } else { &a },
        )?;
    }
    ensure!(saved["version"] == 5 && saved["remaining"] == 1);
    let last = json!({"match_id":id,"version":5,"take":1});
    let mut won = saved.clone();
    won["state"] = "finished".into();
    won["version"] = 6.into();
    won["remaining"] = 0.into();
    won["turn_id"] = Value::Null;
    won["expires_at"] = Value::Null;
    won["winner_id"] = saved["second_id"].clone();
    let route = get(owner, "match.route", key.clone(), &a)?;
    ensure!(route["owner"] == route["node"] && route["epoch"] == 1);
    db.check_lease(&route, before)?;
    let original = get(owner, "match.route", live.clone(), &c)?;
    ensure!(original["epoch"] == 1 && original["owner"] == route["node"]);
    readiness(owner, 200)?;
    check()?;
    let before = db.clock()?;
    let fault = db.name;
    link.arm(fault)?;
    ensure!(link.armed());
    ensure!(
        owner.call("match.move", last.clone(), Some(&b), 503)? == json!({"error":"unavailable"})
    );
    let start = link.cut_at().context("Missed database cut")?;
    let committed = fault == "after_commit";
    let observed = if committed { &won } else { &saved };
    ensure!(get(peer, "match.get", key.clone(), &a)? == *observed);
    let lease = get(peer, "match.route", key.clone(), &b)?;
    ensure!(
        lease["owner"] == route["node"] && lease["owner"] != lease["node"] && lease["epoch"] == 1
    );
    if committed {
        db.check_lease(&lease, before)?;
    } else {
        ensure!(lease["expires_at"] == route["expires_at"]);
    }
    conflict(peer, &last, &b, "not_owner")?;
    readiness(owner, 503)?;
    readiness(peer, 200)?;
    readiness(control, 200)?;
    let [x, y] = pair(control)?;
    let other = begin(control, &x, &y)?;
    let other_key = json!({"match_id":other["match_id"]});
    ensure!(get(control, "match.get", other_key.clone(), &y)? == other);
    let durable = |settled: bool| -> Result<()> {
        let records = db.sql(&format!(
            "SELECT version, remaining, winner_id, account_id, coins, points
            FROM keldryon.matches LEFT JOIN keldryon.wallet_ledger USING(match_id)
            WHERE match_id={id}"
        ))?;
        let winner = number(&saved, "second_id")?;
        ensure!(
            records
                == if settled {
                    format!("6|0|{winner}|{winner}|10|1")
                } else {
                    "5|1||||".into()
                }
        );
        Ok(())
    };
    durable(committed)?;
    let mut history = if committed {
        rewards(peer, &a, &b, &[&won])?
    } else {
        ensure!(get(peer, "wallet.history", json!({}), &b)? == json!({"items":[]}));
        Value::Null
    };
    let (mut current, _) = db.expired(peer, &key, &b, &lease, start)?;
    ensure!(get(peer, "match.get", key.clone(), &b)? == *observed);
    let mut elapsed = Duration::ZERO;
    if committed {
        conflict(peer, &last, &b, "conflict")?;
        ensure!(get(peer, "match.route", key.clone(), &a)? == current);
    } else {
        ensure!(get(peer, "match.move", last.clone(), &b)? == won);
        elapsed = start.elapsed();
        current = get(peer, "match.route", key.clone(), &b)?;
        ensure!(current["epoch"] == 2 && current["owner"] == lease["node"]);
        history = rewards(peer, &a, &b, &[&won])?;
    }
    ensure!(get(peer, "match.get", live.clone(), &d)? == active);
    let resumed = get(
        peer,
        "match.move",
        json!({"match_id":active_id,"version":1,"take":2}),
        &d,
    )?;
    if committed {
        elapsed = start.elapsed();
    }
    ensure!(start.elapsed() <= LIMIT && resumed["version"] == 2 && resumed["remaining"] == 7);
    let new = get(peer, "match.route", live.clone(), &c)?;
    ensure!(new["owner"] == lease["node"] && new["epoch"] == 2);
    readiness(owner, 503)?;
    ensure!(link.offline());
    link.reconnect();
    readiness(owner, 200)?;
    ensure!(get(owner, "match.route", live.clone(), &c)? == remote_route(&new, &route["node"]));
    let legal = json!({"match_id":active_id,"version":2,"take":3});
    conflict(owner, &legal, &c, "not_owner")?;
    ensure!(get(peer, "match.route", live.clone(), &d)? == new);
    ensure!(
        get(owner, "match.get", live.clone(), &c)? == resumed
            && get(peer, "match.get", live.clone(), &d)? == resumed
    );
    let advanced = get(peer, "match.move", legal, &c)?;
    ensure!(advanced["version"] == 3 && advanced["remaining"] == 4);
    ensure!(get(owner, "match.get", live, &d)? == advanced);
    conflict(peer, &last, &b, "conflict")?;
    ensure!(get(owner, "match.route", key.clone(), &a)? == remote_route(&current, &route["node"]));
    ensure!(get(peer, "match.route", key.clone(), &b)? == current);
    for (g, t) in [(owner, &a), (peer, &b)] {
        ensure!(get(g, "match.get", key.clone(), t)? == won);
        ensure!(rewards(g, &a, &b, &[&won])? == history);
        ensure!(get(g, "leaderboard.me", json!({}), &a)? == json!({"rank":null,"score":0}));
        ensure!(
            get(g, "inventory.list", json!({}), &b)?["items"]
                == json!([{"item":"victory_pin","quantity":1}])
        );
        ensure!(get(g, "inventory.list", json!({}), &a)?["items"] == json!([]));
    }
    durable(true)?;
    ensure!(get(control, "match.get", other_key, &x)? == other);
    println!(
        "PostgreSQL {fault} recovery={:.3}s ready=200->503->200 epoch=1->2 version={}->6 awards=1 control=ok",
        elapsed.as_secs_f64(),
        observed["version"]
    );
    Ok(())
}

fn disconnects(root: &Path, cluster: &Cluster) -> Result<()> {
    let binary = game::binary(root);
    cluster.sql("postgres", "CREATE ROLE neighbor LOGIN")?;
    cluster.sql("postgres", "CREATE DATABASE control OWNER neighbor")?;
    let mut env = game_env(cluster, "control");
    env.insert(
        "KELDRYON_DATABASE_URL".into(),
        cluster.url("control", "neighbor"),
    );
    game::migrate(&binary, &env)?;
    let control = Game::start(&binary, &env)?;
    let link = private_link(cluster, MATCH_UPDATE)?;
    for name in ["before_update", "after_commit"] {
        check()?;
        let env = create_game(root, cluster, name)?;
        let mut isolated = env.clone();
        isolated.insert(
            "KELDRYON_DATABASE_URL".into(),
            format!("{} sslmode=disable", link.url(name, ROLE)),
        );
        let owner = Game::start(&binary, &isolated)?;
        let peer = Game::start(&binary, &env)?;
        database_cut(&Database { cluster, name }, &owner, &peer, &control, &link)?;
        peer.stop()?;
        owner.stop()?;
    }
    link.close()?;
    control.stop()
}

pub fn failover(root: &Path, args: &[String]) -> Result<()> {
    ensure!(args.is_empty(), "Usage: cargo xtask failover");
    // Defer interruption until the local cluster and child guards can unwind.
    for sig in [libc::SIGINT, libc::SIGTERM] {
        // SAFETY: this single-command process installs a handler that only
        // stores into a lock-free atomic. Child exec restores defaults.
        let previous = unsafe { libc::signal(sig, interrupt as *const () as libc::sighandler_t) };
        ensure!(
            previous != libc::SIG_ERR,
            "Could not install interruption handler"
        );
    }
    let cluster = new_cluster()?;
    let db = Database {
        cluster: &cluster,
        name: "failover",
    };
    let env = create_game(root, &cluster, db.name)?;
    let binary = game::binary(root);
    let mut left = Game::start(&binary, &env)?;
    let right = Game::start(&binary, &env)?;
    stalled_write(&db, &mut left, &right)?;
    let accounts = pair(&left)?;
    let independent = pair(&left)?;
    let (owner, standby, ready) = contest(left, right, &accounts)?;
    let (owner, playing) = takeover(
        &db,
        owner,
        &standby,
        ready,
        &accounts,
        Fault::Pause(&independent),
    )?;
    let survivor = owner.context("Missing original owner")?;
    let (_, recovered) = takeover(&db, standby, &survivor, playing, &accounts, Fault::Kill)?;
    ensure!(recovered["version"] == 4 && recovered["remaining"] == 2);
    let id = number(&recovered, "match_id")?;
    let [a, b] = accounts;
    get(
        &survivor,
        "match.move",
        json!({"match_id":id,"version":4,"take":1}),
        &a,
    )?;
    let last = json!({"match_id":id,"version":5,"take":1});
    let done = get(&survivor, "match.move", last.clone(), &b)?;
    ensure!(done["state"] == "finished" && done["winner_id"] == done["second_id"]);
    conflict(&survivor, &last, &b, "conflict")?;
    ensure!(get(&survivor, "match.get", json!({"match_id":id}), &a)? == done);
    rewards(&survivor, &a, &b, &[&done])?;
    ensure!(db.sql("SELECT count(*) FROM keldryon.wallet_ledger")? == "1");
    survivor.stop()?;
    disconnects(root, &cluster)?;
    cluster.close()?;
    check()?;
    println!(
        "Failover OK: exclusive ownership, independent match, stale writer rejected, one reward"
    );
    Ok(())
}
