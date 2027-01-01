//! Transfer a live synthetic game between separate disposable clusters.
use super::*;
use crate::game::Game;
use crate::offline::private;
use serde_json::{Value, json};
use std::io::Write;

pub(crate) struct Snapshot {
    pub(crate) players: [Value; 2],
    pub(crate) profile: Value,
    pub(crate) save: Value,
    pub(crate) done: Value,
    pub(crate) history: Value,
    pub(crate) playing: Value,
}

pub(crate) fn token(account: &Value) -> Result<&str> {
    account["token"].as_str().context("missing player session")
}

fn ok(g: &Game, op: &str, input: Value, who: &str) -> Result<Value> {
    g.call(op, input, Some(who), 200)
}

pub(crate) fn begin(g: &Game, a: &str, b: &str) -> Result<Value> {
    let rule = json!({"region":"local","turn_seconds":300});
    ensure!(
        ok(g, "queue.join", rule.clone(), a)?["state"] == "queued",
        "unexpected pairing"
    );
    let ticket = ok(g, "queue.join", rule, b)?;
    let id = &ticket["match_id"];
    for actor in [a, b] {
        ok(
            g,
            "match.ready",
            json!({"match_id":id,"accept":true}),
            actor,
        )?;
    }
    let first = ok(
        g,
        "match.move",
        json!({"match_id":id,"version":0,"take":3}),
        a,
    )?;
    ensure!(
        first["state"] == "playing" && first["version"] == 1,
        "unexpected first move"
    );
    Ok(first)
}

pub(crate) fn finish(g: &Game, a: &str, b: &str, first: &Value) -> Result<Value> {
    let mut last = Value::Null;
    let mut done = Value::Null;
    for (index, take) in [2, 3, 2, 1, 1].into_iter().enumerate() {
        last = json!({"match_id":first["match_id"],"version":index+1,"take":take});
        done = ok(
            g,
            "match.move",
            last.clone(),
            if index % 2 == 0 { b } else { a },
        )?;
    }
    ensure!(
        done["state"] == "finished" && done["winner_id"] == first["second_id"],
        "unexpected result"
    );
    ensure!(
        g.call("match.move", last, Some(b), 409)? == json!({"error":"conflict"}),
        "repeat accepted"
    );
    Ok(done)
}

pub(super) fn play(g: &Game, a: &str, b: &str) -> Result<Value> {
    finish(g, a, b, &begin(g, a, b)?)
}

pub(crate) fn rewards(g: &Game, a: &str, b: &str, matches: &[&Value]) -> Result<Value> {
    ensure!(
        ok(g, "wallet.get", json!({}), a)? == json!({"coins":0})
            && ok(g, "wallet.get", json!({}), b)? == json!({"coins":10*matches.len()})
            && ok(g, "leaderboard.me", json!({}), b)? == json!({"rank":1,"score":matches.len()}),
        "unexpected rewards"
    );
    let result = ok(g, "wallet.history", json!({}), b)?;
    let rows = result["items"].as_array().context("missing ledger")?;
    ensure!(
        rows.iter()
            .map(|item| &item["match_id"])
            .eq(matches.iter().map(|m| &m["match_id"])),
        "ledger mismatch"
    );
    Ok(result["items"].clone())
}

pub(crate) fn records(g: &Game, a: &str, b: &str, profile: &Value, save: &Value) -> Result<()> {
    let owner = json!({"owner_id":profile["owner_id"]});
    let key = json!({"owner_id":profile["owner_id"],"name":save["name"]});
    ensure!(
        ok(g, "profile.get", owner.clone(), a)? == *profile
            && ok(g, "object.get", key.clone(), a)? == *save,
        "save mismatch"
    );
    g.call("profile.get", owner.clone(), Some(b), 403)?;
    g.call("object.get", key, Some(b), 404)?;
    ensure!(
        ok(g, "object.list", owner, b)? == json!({"items":[],"next":null}),
        "private record listed"
    );
    g.call("object.put", save.clone(), Some(b), 403)?;
    Ok(())
}

pub(crate) fn seed(g: &Game) -> Result<Snapshot> {
    let players = [g.register()?, g.register()?];
    let (a, b) = (token(&players[0])?, token(&players[1])?);
    let owner = &players[0]["id"];
    let profile = ok(
        g,
        "profile.put",
        json!({"owner_id":owner,"version":0,"data":{"level":7}}),
        a,
    )?;
    let save = ok(
        g,
        "object.put",
        json!({"owner_id":owner,"version":0,"name":"save","data":[1,2]}),
        a,
    )?;
    ensure!(
        profile["data"] == json!({"level":7})
            && profile["version"].as_u64().is_some_and(|v| v > 0)
            && save["data"] == json!([1, 2])
            && save["public_read"] == false,
        "fixture data mismatch"
    );
    let done = play(g, a, b)?;
    let history = rewards(g, a, b, &[&done])?;
    let playing = begin(g, a, b)?;
    Ok(Snapshot {
        players,
        profile,
        save,
        done,
        history,
        playing,
    })
}

pub(crate) fn check_snapshot(g: &Game, a: &str, b: &str, s: &Snapshot) -> Result<Value> {
    records(g, a, b, &s.profile, &s.save)?;
    ensure!(
        ok(g, "match.get", json!({"match_id":s.done["match_id"]}), b)? == s.done
            && rewards(g, a, b, &[&s.done])? == s.history,
        "finished game changed"
    );
    let key = json!({"match_id":s.playing["match_id"]});
    ensure!(
        ok(g, "match.current", json!({}), b)?["match_id"] == key["match_id"]
            && ok(g, "match.get", key.clone(), a)? == s.playing,
        "live game changed"
    );
    ok(g, "match.route", key, b)
}

pub(crate) fn sign_in(g: &Game, player: &Value) -> Result<Value> {
    ensure!(
        g.call("auth.me", json!({}), Some(token(player)?), 401)? == json!({"error":"unauthorized"}),
        "old session active"
    );
    let login = g.call(
        "auth.login",
        json!({"name":player["name"],"secret":player["secret"]}),
        None,
        200,
    )?;
    ensure!(
        login["id"] == player["id"] && login["name"] == player["name"],
        "wrong identity"
    );
    Ok(login)
}

pub(crate) fn verify(g: &Game, s: &Snapshot) -> Result<()> {
    let players = [sign_in(g, &s.players[0])?, sign_in(g, &s.players[1])?];
    let (a, b) = (token(&players[0])?, token(&players[1])?);
    let route = check_snapshot(g, a, b, s)?;
    ensure!(
        route["epoch"] == 0 && route["owner"].is_null(),
        "old lease retained"
    );
    let mut input = s.save.clone();
    input["data"] = json!([3]);
    let updated = ok(g, "object.put", input, a)?;
    ensure!(
        updated["version"].as_u64().context("missing version")?
            > s.save["version"]
                .as_u64()
                .context("missing previous version")?
            && updated["data"] == json!([3]),
        "save failed"
    );
    g.call("object.put", s.save.clone(), Some(a), 409)?;
    records(g, a, b, &s.profile, &updated)?;
    let other = finish(g, a, b, &s.playing)?;
    let route = ok(g, "match.route", json!({"match_id":other["match_id"]}), b)?;
    ensure!(
        route["epoch"].as_u64().is_some_and(|x| x > 0),
        "resumed lease missing"
    );
    let history = rewards(g, a, b, &[&other, &s.done])?;
    ensure!(s.history == json!([history[1]]), "reward ledger changed");
    Ok(())
}

fn check_truncation(clients: Clients<'_>, archive: &Path) -> Result<()> {
    // The catalog size depends on PostgreSQL and the dump compression.
    // Only the synthetic fixture is read into memory for this check.
    let data = fs::read(archive)?;
    let mut probe = NamedTempFile::new_in(archive.parent().context("archive parent")?)?;
    let (mut low, mut high) = (0, data.len());
    while high - low > 1 {
        let mid = (low + high) / 2;
        probe.rewind()?;
        probe.write_all(&data[..mid])?;
        probe.as_file().set_len(mid as u64)?;
        probe.rewind()?;
        if clients.catalog(probe.as_file())? {
            high = mid;
        } else {
            low = mid;
        }
    }
    let middle = (high + data.len()) / 2;
    ensure!(
        0 < high && high < middle && middle + 64 < data.len(),
        "no body to truncate"
    );
    for (target, end) in [("mid_data", middle), ("short_tail", data.len() - 64)] {
        probe.rewind()?;
        probe.write_all(&data[..end])?;
        probe.as_file().set_len(end as u64)?;
        probe.flush()?;
        ensure!(
            probe.as_file().metadata()?.len() == end as u64,
            "bad fixture length"
        );
        let e = clients
            .restore(probe.path(), target)
            .err()
            .context("accepted damaged archive")?;
        ensure!(
            [IMPORT_FAILED, UNVERIFIED].contains(&e.to_string().as_str())
                && clients.sql(target, EMPTY)? == "t",
            "missing rollback"
        );
    }
    Ok(())
}

pub fn recovery(root: &Path, args: &[String]) -> Result<()> {
    ensure!(args.is_empty(), "Usage: cargo xtask recovery");
    let folder = tempfile::tempdir_in("/tmp")?;
    let archive = folder.path().join("transfer.dump");
    let mut random = [0; 32];
    getrandom::fill(&mut random).map_err(|_| anyhow!("randomness unavailable"))?;
    let admin: String = random.iter().map(|b| format!("{b:02x}")).collect();
    let binary = game::binary(root);
    let s = {
        let source = new_cluster()?;
        let mut env = create_game(root, &source, "original")?;
        env.insert("KELDRYON_ADMIN_TOKEN".into(), admin.clone());
        let g = Game::start(&binary, &env)?;
        let s = seed(&g)?;
        ensure!(
            source.sql(
                "original",
                "SELECT EXISTS (SELECT FROM keldryon.match_leases WHERE owner IS NOT NULL)"
            )? == "t",
            "source lease missing"
        );
        dump(&source, &archive, "original")?;
        private(&archive.metadata()?, 0o600)?;
        check_truncation(Clients::Local(&source), &archive)?;
        let route = check_snapshot(&g, token(&s.players[0])?, token(&s.players[1])?, &s)?;
        ensure!(
            route["epoch"].as_u64().is_some_and(|x| x > 0)
                && ok(&g, "admin.overview", json!({}), &admin)?["sessions"] == 2,
            "source changed"
        );
        g.stop()?;
        source.close()?;
        s
    };
    println!("Damaged import rolled back, source verified and removed");
    let target = new_cluster()?;
    restore(&target, &archive, "recovered")?;
    for table in ["sessions", "match_leases"] {
        ensure!(
            target.sql(
                "recovered",
                &format!("SELECT count(*) FROM keldryon.{table}")
            )? == "0",
            "restored transient records"
        );
    }
    let g = Game::start(&binary, &game_env(&target, "recovered"))?;
    ensure!(
        g.call("admin.overview", json!({}), Some(&admin), 403)?
            == json!({"error":"admin_disabled"}),
        "admin enabled"
    );
    verify(&g, &s)?;
    g.stop()?;
    target.close()?;
    println!(
        "Fresh cluster OK: new sessions, private records, resumed match, two rewards, admin disabled"
    );
    Ok(())
}
