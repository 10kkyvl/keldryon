//! Read-only viewers bind to one session without occupying an extra seat.
use super::{
    competition::*,
    projects::{nonce, race},
    recovery::token,
    *,
};
use crate::game::Game;
use serde_json::{Value, json};

fn pair(g: &Game, a: &str, b: &str, ruleset: &str) -> Result<Value> {
    let rule = json!({"region":"duel-1","turn_seconds":60,"ruleset":ruleset});
    ensure!(
        get(g, "queue.join", rule.clone(), a)?["state"] == "queued",
        "first seat not queued"
    );
    let m = get(g, "queue.join", rule, b)?;
    ensure!(m["state"] == "ready", "pair not ready");
    Ok(json!({"match_id":m["match_id"]}))
}

pub fn spectators(root: &Path, args: &[String]) -> Result<()> {
    let mut db = Competition::new(root, args)?;
    let owner = &nonce()?;
    db.env.insert("KELDRYON_ADMIN_TOKEN".into(), owner.clone());
    let g = db.start()?;
    let policy = get(
        &g,
        "admin.limit",
        json!({"revision":0,"enabled":true,"cap_cents":550}),
        owner,
    )?;
    get(&g, "admin.reserve", reservation(&policy, "one"), owner)?;
    let [first, second, observer, other, extra] = players(&g)?;
    let (a, b, c, d, e) = (
        token(&first)?,
        token(&second)?,
        token(&observer)?,
        token(&other)?,
        token(&extra)?,
    );
    let key = pair(&g, a, b, "sparks")?;
    let id = &key["match_id"];
    let before = get(&g, "match.get", key.clone(), a)?;
    let mut budget = get(&g, "admin.budget", json!({}), owner)?;
    ensure!(
        budget["active"] == 1 && budget["slots"] == 1,
        "unexpected seats"
    );
    let invitation = |p: &Value| json!({"match_id":id,"player_id":p["id"]});
    let (invite, alt, spare) = (
        invitation(&observer),
        invitation(&other),
        invitation(&extra),
    );
    let (view, grant, revoke) = ("spectator.get", "spectator.invite", "spectator.revoke");
    let ready = json!({"state":"ready","version":0,"remaining":12});
    g.call(view, key.clone(), None, 401)?;
    g.call(view, key.clone(), Some(c), 404)?;
    for op in [grant, revoke] {
        g.call(op, invite.clone(), Some(d), 404)?;
        g.call(op, invitation(&first), Some(b), 404)?;
        let mut request = invite.clone();
        request["expires_at"] = json!(1);
        g.call(op, request, Some(a), 400)?;
    }
    let tick = get(&g, grant, invite.clone(), a)?;
    ensure!(
        get(&g, grant, invite.clone(), b)? == tick && get(&g, view, key.clone(), c)? == ready,
        "invite changed"
    );
    g.call(view, key.clone(), Some(d), 404)?;
    g.call(view, invite.clone(), Some(c), 400)?;
    let requests = [&alt, &spare];
    let outcomes = race(2, |i| {
        g.call_any(grant, requests[i].clone(), Some(b), &[200, 409])
    })?;
    ensure!(
        outcomes
            .iter()
            .filter(|v| **v == json!({"error":"conflict"}))
            .count()
            == 1,
        "extra invitation"
    );
    let granted = requests[usize::from(outcomes[0].get("error").is_some())];
    for changed in [true, false] {
        ensure!(
            get(&g, revoke, granted.clone(), a)? == json!({"revoked":changed}),
            "revocation not idempotent"
        );
    }
    get(&g, grant, alt.clone(), b)?;
    ensure!(
        get(&g, view, key.clone(), d)? == ready
            && get(&g, "match.current", json!({}), c)?
                == json!({"state":"idle","match_id":null,"queue_id":null,"region":null,"turn_seconds":null,"expires_at":null}),
        "viewer became participant"
    );
    let accept = json!({"match_id":id,"accept":true});
    g.call("match.ready", accept.clone(), Some(c), 404)?;
    for op in ["match.get", "match.rules", "match.revision", "match.route"] {
        g.call(op, key.clone(), Some(c), 404)?;
    }
    ensure!(
        get(&g, "match.get", key.clone(), a)? == before
            && get(&g, "match.route", key.clone(), b)?["epoch"] == 0
            && get(&g, "admin.budget", json!({}), owner)? == budget,
        "spectator changed game state"
    );
    let session = login(&g, &observer)?;
    let new = token(&session)?;
    g.call(view, key.clone(), Some(new), 404)?;
    let sessions = get(&g, "auth.sessions", json!({}), c)?;
    let current = rows(&sessions, "sessions")?
        .iter()
        .find(|s| s["current"] == true)
        .context("missing current session")?;
    ensure!(
        get(&g, "auth.revoke", json!({"id":current["id"]}), new)? == json!({"revoked":true}),
        "session revocation failed"
    );
    g.call(view, key.clone(), Some(c), 401)?;
    g.call(view, key.clone(), Some(new), 404)?;
    get(&g, grant, invite.clone(), b)?;
    ensure!(
        get(&g, view, key.clone(), new)? == ready,
        "new session not invited"
    );
    for t in [a, b] {
        get(&g, "match.ready", accept.clone(), t)?;
    }
    ensure!(
        get(&g, view, key.clone(), new)? == json!({"state":"playing","version":0,"remaining":12}),
        "wrong opening view"
    );
    let first_move = json!({"match_id":id,"version":0,"take":3});
    g.call("match.move", first_move.clone(), Some(new), 404)?;
    ensure!(
        get(&g, "match.get", key.clone(), b)?["version"] == 0,
        "spectator made a move"
    );
    let opening = get(&g, "match.move", first_move, a)?;
    let playing = json!({"state":"playing","version":1,"remaining":9});
    ensure!(
        get(&g, view, key.clone(), new)? == playing
            && get(&g, revoke, invite.clone(), a)?["revoked"] == true,
        "revoke failed"
    );
    g.call(view, key.clone(), Some(new), 404)?;
    ensure!(
        get(&g, view, key.clone(), d)? == playing,
        "wrong second view"
    );
    get(&g, grant, spare.clone(), a)?;
    db.sql(&format!(
        "UPDATE keldryon.spectator_invites SET expires_at=clock_timestamp() WHERE account_id={}",
        extra["id"]
    ))?;
    g.call(view, key.clone(), Some(e), 404)?;
    g.stop()?;

    let g = db.start()?;
    for (t, p) in [(new, &observer), (e, &extra)] {
        g.call(view, key.clone(), Some(t), 404)?;
        g.call(view, key.clone(), Some(token(&login(&g, p)?)?), 404)?;
    }
    ensure!(
        get(&g, view, key.clone(), d)? == playing,
        "wrong viewer after restart"
    );
    get(&g, grant, spare.clone(), a)?;
    ensure!(
        get(&g, "admin.budget", json!({}), owner)? == budget,
        "extra booking"
    );
    let result = recovery::finish(&g, a, b, &opening)?;
    ensure!(
        result["first_id"] == first["id"]
            && result["second_id"] == second["id"]
            && result["winner_id"] == second["id"]
            && get(&g, view, key.clone(), d)?
                == json!({"state":"finished","version":6,"remaining":0}),
        "wrong final view"
    );
    g.call(view, key.clone(), Some(e), 404)?;
    g.call(grant, invite, Some(a), 409)?;
    ensure!(
        get(&g, revoke, alt, b)?["revoked"] == true,
        "revocation after finish failed"
    );
    g.call(view, key.clone(), Some(d), 404)?;
    budget["active"] = json!(0);
    ensure!(
        get(&g, "admin.budget", json!({}), owner)? == budget
            && get(&g, "wallet.get", json!({}), b)? == json!({"coins":10}),
        "award or capacity mismatch"
    );
    for t in [a, new, d, e] {
        ensure!(
            get(&g, "wallet.get", json!({}), t)? == json!({"coins":0})
                && get(&g, "inventory.list", json!({}), t)? == json!({"items":[]}),
            "wrong recipient"
        );
    }
    ensure!(
        db.sql("SELECT account_id FROM keldryon.wallet_ledger")?
            .parse::<u64>()?
            == second["id"],
        "unexpected ledger recipient"
    );
    let invite = |m: &Value| json!({"match_id":m["match_id"],"player_id":observer["id"]});
    let decline = |m: &Value| json!({"match_id":m["match_id"],"accept":false});
    for (rule, revision) in [("stride", 2), ("sparks", 1)] {
        let m = pair(&g, a, b, rule)?;
        g.call(grant, invite(&m), Some(a), 409)?;
        get(&g, "match.ready", decline(&m), a)?;
        get(
            &g,
            "admin.rule",
            json!({"ruleset":"sparks","action":"activate","revision":revision}),
            owner,
        )?;
    }
    let m = pair(&g, a, b, "sparks")?;
    get(&g, grant, invite(&m), a)?;
    let fresh = login(&g, &observer)?;
    let sessions = [new, token(&fresh)?];
    let claims = race(2, |i| {
        g.call_any(view, m.clone(), Some(sessions[i]), &[200, 404])
    })?;
    ensure!(
        claims.contains(&ready) && claims.contains(&json!({"error":"not_found"})),
        "concurrent claims mismatch"
    );
    get(&g, "match.ready", decline(&m), a)?;
    g.call(view, m, Some(new), 404)?;
    g.stop()?;
    db.cluster.close()?;
    println!(
        "Spectator projection, two seats, session binding, revocation, expiry, restart and settlement OK"
    );
    Ok(())
}
