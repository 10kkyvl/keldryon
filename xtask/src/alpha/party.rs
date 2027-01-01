use super::*;

fn one_winner(attempts: &[Value; 2]) -> Result<()> {
    ensure!(
        attempts.iter().filter(|r| r["changed"] == true).count() == 1
            && attempts.iter().filter(|r| r["error"] == "conflict").count() == 1
    );
    Ok(())
}
pub(super) fn run(s: &Suite, g: &Game) -> Result<()> {
    let [lead, first, second, peer] = players(g)?;
    let (a, b, c, d) = (
        token(&lead)?,
        token(&first)?,
        token(&second)?,
        token(&peer)?,
    );
    let player = |p: &Value| json!({"player_id":p["id"]});
    for p in [&first, &second, &peer] {
        rpc(g, "friend.request", player(p), a)?;
        rpc(g, "friend.accept", player(&lead), token(p)?)?;
    }
    let group = rpc(g, "group.create", json!({"name":"Friends"}), a)?;
    rpc(g, "group.invite", add(&group, player(&first)), a)?;
    rpc(g, "group.accept", group.clone(), b)?;
    rpc(g, "chat.send", add(&group, json!({"text":"Lobby"})), b)?;
    let get = |t: &str| rpc(g, "party.get", json!({}), t);
    let invite = |key: &Value, p: &Value, t: &str, status| {
        g.call("party.invite", add(key, player(p)), Some(t), status)
    };
    deny(g, "party.create", json!({"capacity":9}), a, 400)?;
    let key = rpc(g, "party.create", json!({"capacity":2}), a)?;
    invite(&key, &peer, a, 200)?;
    ensure!(rpc(g, "party.decline", key.clone(), d)?["changed"] == true);
    // A block must retire the invitation even after unblocking.
    invite(&key, &peer, a, 200)?;
    rpc(g, "friend.block", player(&lead), d)?;
    invite(&key, &peer, a, 403)?;
    rpc(g, "friend.unblock", player(&lead), d)?;
    deny(g, "party.accept", key.clone(), d, 404)?;
    invite(&key, &peer, a, 200)?;
    s.sql(&format!(
        "UPDATE keldryon.party_invites SET expires_at=now()-interval '1 second' WHERE party_id={}",
        key["party_id"]
    ))?;
    deny(g, "party.accept", key.clone(), d, 404)?;
    for p in [&first, &second] {
        for changed in [true, false] {
            ensure!(invite(&key, p, a, 200)?["changed"] == changed);
        }
        ensure!(
            rpc(g, "party.invitations", json!({}), token(p)?)?["invites"][0]["party_id"]
                == key["party_id"]
        );
    }
    let attempts = race(|i| g.call_any("party.accept", key.clone(), Some([b, c][i]), &[200, 409]))?;
    one_winner(&attempts)?;
    let (t, free) = if attempts[0]["changed"] == true {
        (b, c)
    } else {
        (c, b)
    };
    ensure!(rpc(g, "party.accept", key.clone(), t)? == json!({"changed":false}));
    ensure!(get(free)?["party_id"].is_null());
    let conf = add(&key, json!({"revision":get(a)?["revision"],"ready":true}));
    for (who, ready) in [(t, false), (a, true)] {
        rpc(g, "party.confirm", conf.clone(), who)?;
        ensure!(get(t)?["ready"] == ready);
    }
    rpc(g, "party.leave", key.clone(), t)?;
    deny(g, "party.confirm", conf, a, 409)?;
    ensure!(get(a)?["ready"] == false);
    ensure!(!array(&rpc(g, "group.members", group.clone(), b)?["members"])?.is_empty());
    ensure!(
        rpc(g, "chat.list", add(&group, json!({"after":0})), b)?["messages"][0]["text"] == "Lobby"
    );
    ensure!(
        array(&rpc(g, "friend.list", json!({}), a)?["players"])?
            .iter()
            .all(|v| v["state"] == "friend")
    );
    rpc(g, "party.leave", key, a)?;
    ensure!(get(a)?["party_id"].is_null());
    let key = rpc(g, "party.create", json!({"capacity":4}), a)?;
    for p in [&first, &second, &peer] {
        invite(&key, p, a, 200)?;
    }
    for t in [b, c] {
        rpc(g, "party.accept", key.clone(), t)?;
    }
    let previous = get(b)?;
    let successor = |id: &Value| add(&key, json!({"successor_id":id}));
    deny(g, "party.leave", successor(&Value::Null), a, 400)?;
    deny(g, "party.leave", successor(&peer["id"]), a, 409)?;
    deny(g, "party.leave", successor(&second["id"]), b, 403)?;
    ensure!(get(b)? == previous);
    rpc(g, "party.leave", successor(&second["id"]), a)?;
    ensure!(get(b)?["leader_id"] == second["id"]);
    invite(&key, &peer, a, 403)?;
    deny(g, "party.accept", key.clone(), d, 404)?;
    rpc(
        g,
        "admin.access",
        json!({"id":second["id"],"disabled":true}),
        &s.admin,
    )?;
    ensure!(get(b)?["leader_id"] == first["id"]);
    rpc(g, "party.leave", key, b)?;
    ensure!(get(b)?["party_id"].is_null());
    rpc(g, "friend.request", player(&peer), b)?;
    rpc(g, "friend.accept", player(&first), d)?;
    let create = |t| rpc(g, "party.create", json!({"capacity":2}), t);
    let keys = [create(a)?, create(b)?];
    for (key, t) in keys.iter().zip([a, b]) {
        invite(key, &peer, t, 200)?;
    }
    one_winner(&race(|i| {
        g.call_any("party.accept", keys[i].clone(), Some(d), &[200, 409])
    })?)?;
    ensure!(
        s.sql(&format!(
            "SELECT count(*) FROM keldryon.party_members WHERE account_id={}",
            peer["id"]
        ))? == "1"
    );
    Ok(())
}
