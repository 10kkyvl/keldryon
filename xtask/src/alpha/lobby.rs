use super::*;

pub(super) fn run(s: &Suite, g: &Game) -> Result<()> {
    let [owner, a, b, outsider] = players(g)?;
    let (t, out) = (token(&owner)?, token(&outsider)?);
    g.call("lobby.current", json!({}), None, 401)?;
    for capacity in [json!(1), json!(9), json!(true), json!("2")] {
        deny(g, "lobby.create", json!({"capacity":capacity}), t, 400)?;
    }
    for invalid in [0, -1, 1i64 << 53] {
        deny(g, "lobby.get", json!({"lobby_id":invalid}), t, 400)?;
    }
    let key = rpc(g, "lobby.create", json!({"capacity":2}), t)?;
    let invite = |who: &Value| add(&key, json!({"account_id":who["id"]}));
    ensure!(rpc(g, "lobby.current", json!({}), t)? == key);
    deny(g, "lobby.create", json!({"capacity":2}), t, 409)?;
    deny(g, "lobby.start", key.clone(), t, 409)?;
    deny(g, "lobby.invite", invite(&owner), t, 400)?;
    deny(
        g,
        "lobby.invite",
        add(&key, json!({"account_id":9007199254740991u64})),
        t,
        404,
    )?;
    deny(g, "lobby.join", invite(&a), out, 400)?;
    for player in [&a, &b] {
        for invited in [true, false] {
            ensure!(rpc(g, "lobby.invite", invite(player), t)? == json!({"invited":invited}));
        }
        let items = rpc(g, "lobby.invitations", json!({}), token(player)?)?;
        let entry = &items["invitations"][0];
        ensure!(
            items["invitations"] == json!([entry])
                && entry["expires_at"].as_u64().is_some_and(|n| n > 0)
                && *entry
                    == add(
                        &key,
                        json!({"owner_id":owner["id"],"expires_at":entry["expires_at"]})
                    )
        );
        deny(g, "lobby.get", key.clone(), token(player)?, 403)?;
    }
    ensure!(rpc(g, "lobby.invitations", json!({}), out)? == json!({"invitations":[]}));
    for op in ["lobby.get", "lobby.join", "lobby.start", "lobby.heartbeat"] {
        deny(g, op, key.clone(), out, 403)?;
    }
    ensure!(rpc(g, "lobby.leave", key.clone(), out)? == json!({"left":false}));
    let conflict = json!({"error":"conflict"});
    let results = race::<2>(|i| {
        g.call_any(
            "lobby.join",
            key.clone(),
            Some(token([&a, &b][i])?),
            &[200, 409],
        )
    })?;
    let (guest, waiting) = if results[0] == key {
        ensure!(results[1] == conflict);
        (&a, &b)
    } else {
        ensure!(results[0] == conflict && results[1] == key);
        (&b, &a)
    };
    let (peer, w) = (token(guest)?, token(waiting)?);
    ensure!(rpc(g, "lobby.join", key.clone(), peer)? == key);
    ensure!(rpc(g, "lobby.invitations", json!({}), peer)? == json!({"invitations":[]}));
    ensure!(
        rpc(g, "lobby.get", key.clone(), peer)?
            == add(
                &key,
                json!({"capacity":2,"owner_id":owner["id"],
        "members":[{"account_id":owner["id"],"present":true},{"account_id":guest["id"],"present":true}]})
            )
    );
    deny(g, "lobby.invite", invite(guest), t, 409)?;
    deny(g, "lobby.invite", invite(&outsider), peer, 403)?;
    deny(g, "lobby.start", key.clone(), peer, 403)?;
    let starts = race::<2>(|_| g.call_any("lobby.start", key.clone(), Some(t), &[200, 409]))?;
    ensure!(starts.iter().filter(|v| **v == conflict).count() == 1);
    let m = starts
        .iter()
        .find(|v| v.get("match_id").is_some())
        .context("Missing start")?;
    ensure!(rpc(g, "match.current", json!({}), peer)?["match_id"] == m["match_id"]);
    let state = rpc(g, "match.get", m.clone(), peer)?;
    ensure!(
        state["state"] == "ready"
            && state["first_id"] == owner["id"]
            && state["second_id"] == guest["id"]
    );
    rpc(g, "match.ready", add(m, json!({"accept":false})), peer)?;
    for left in [true, false] {
        ensure!(rpc(g, "lobby.leave", key.clone(), peer)? == json!({"left":left}));
    }
    deny(g, "lobby.join", key.clone(), peer, 403)?;
    // Neither a full lobby nor occupying another seat consumes an invitation.
    let separate = rpc(g, "lobby.create", json!({"capacity":8}), w)?;
    deny(g, "lobby.join", key.clone(), w, 409)?;
    ensure!(rpc(g, "lobby.current", json!({}), w)? == separate);
    ensure!(rpc(g, "lobby.leave", separate.clone(), w)? == json!({"left":true}));
    ensure!(rpc(g, "lobby.join", key.clone(), w)? == key);
    ensure!(rpc(g, "lobby.leave", separate, w)? == json!({"left":false}));
    rpc(g, "lobby.invite", invite(&outsider), t)?;
    ensure!(rpc(g, "lobby.leave", key.clone(), t)? == json!({"left":true}));
    ensure!(rpc(g, "lobby.get", key.clone(), w)?["owner_id"] == waiting["id"]);
    deny(g, "lobby.join", key.clone(), out, 403)?;
    rpc(g, "lobby.leave", key, w)?;
    expiry(s, g)
}

fn expiry(s: &Suite, g: &Game) -> Result<()> {
    let [owner, guest, other] = players(g)?;
    let (t, o) = (token(&owner)?, token(&other)?);
    let key = rpc(g, "lobby.create", json!({"capacity":3}), t)?;
    let lobby = &key["lobby_id"];
    let invite = |player: &Value| add(&key, json!({"account_id":player["id"]}));
    rpc(g, "lobby.invite", invite(&other), t)?;
    s.sql(&format!(
        "UPDATE keldryon.lobby_invites SET expires_at=now() WHERE lobby_id={lobby}"
    ))?;
    deny(g, "lobby.join", key.clone(), o, 403)?;
    ensure!(rpc(g, "lobby.invitations", json!({}), o)? == json!({"invitations":[]}));
    for player in [&other, &guest] {
        rpc(g, "lobby.invite", invite(player), t)?;
    }
    rpc(g, "lobby.join", key.clone(), token(&guest)?)?;
    rpc(g, "auth.logout", json!({}), token(&guest)?)?;
    deny(g, "lobby.heartbeat", key.clone(), token(&guest)?, 401)?;
    let fresh = login(g, &guest)?;
    let peer = token(&fresh)?;
    let expire = |account: &Value, seconds: u32| {
        s.sql(&format!("UPDATE keldryon.lobby_members SET heartbeat_at=now()-interval '{seconds} seconds' WHERE account_id={}",account["id"]))
    };
    expire(&guest, 31)?;
    ensure!(rpc(g, "lobby.current", json!({}), peer)? == key);
    ensure!(rpc(g, "lobby.get", key.clone(), t)?["members"][1]["present"] == false);
    deny(g, "lobby.start", key.clone(), t, 409)?;
    ensure!(rpc(g, "lobby.heartbeat", key.clone(), peer)? == json!({"present":true}));
    ensure!(rpc(g, "lobby.get", key.clone(), t)?["members"][1]["present"] == true);

    // Make presence expire before the queue ticket while start waits for the game lock.
    for (seat, absent) in [(1, &guest["id"]), (0, &owner["id"])] {
        let ticket = rpc(
            g,
            "queue.join",
            json!({"region":"lobby-wait","turn_seconds":60}),
            peer,
        )?;
        ensure!(ticket["state"] == "queued");
        ensure!(deny(g, "lobby.start", key.clone(), t, 409)? == json!({"error":"conflict"}));
        let result=s.blocked(6,"PERFORM pg_advisory_xact_lock(384271, 5);",&format!(
            "UPDATE keldryon.lobby_members SET heartbeat_at = now() - interval '32 seconds' WHERE account_id = {absent};
            UPDATE keldryon.game_queue SET deadline = now() - interval '1 second' WHERE queue_id = {};",ticket["queue_id"]),
            ||g.call_any("lobby.start",key.clone(),Some(t),&[200,409]))?;
        ensure!(
            result == json!({"error":"conflict"}),
            "Match started with an absent player"
        );
        let roster = rpc(g, "lobby.get", key.clone(), t)?;
        ensure!(
            roster["members"][seat] == json!({"account_id":absent,"present":false})
                && roster["members"][1 - seat]["present"] == true
        );
        for who in [t, peer] {
            ensure!(rpc(g, "match.current", json!({}), who)?["state"] == "idle");
        }
        ensure!(
            s.sql(&format!(
                "SELECT count(*) FROM keldryon.matches WHERE {absent} IN (first_id, second_id)"
            ))? == "0"
        );
        ensure!(
            rpc(g, "lobby.heartbeat", key.clone(), [t, peer][seat])? == json!({"present":true})
        );
    }
    let m = rpc(g, "lobby.start", key.clone(), t)?;
    ensure!(rpc(g, "match.current", json!({}), peer)?["match_id"] == m["match_id"]);
    rpc(g, "match.ready", add(&m, json!({"accept":false})), peer)?;
    rpc(g, "lobby.join", key.clone(), o)?;
    deny(g, "lobby.start", key.clone(), t, 409)?;
    expire(&owner, 90)?;
    deny(g, "lobby.heartbeat", key.clone(), t, 403)?;
    ensure!(rpc(g, "lobby.get", key.clone(), peer)?["owner_id"] == guest["id"]);
    ensure!(rpc(g, "lobby.current", json!({}), t)? == json!({"lobby_id":null}));
    rpc(g, "lobby.invite", invite(&owner), peer)?;
    expire(&guest, 90)?;
    ensure!(rpc(g, "lobby.invitations", json!({}), t)? == json!({"invitations":[]}));
    ensure!(rpc(g, "lobby.get", key.clone(), o)?["owner_id"] == other["id"]);
    expire(&other, 90)?;
    ensure!(rpc(g, "lobby.current", json!({}), o)? == json!({"lobby_id":null}));
    ensure!(
        s.sql(&format!(
            "SELECT count(*) FROM keldryon.lobbies WHERE lobby_id={lobby}"
        ))? == "0"
    );

    let key = rpc(g, "lobby.create", json!({"capacity":2}), t)?;
    let lobby = &key["lobby_id"];
    let ids=s.sql(&format!("INSERT INTO keldryon.accounts(name) SELECT 'invite_{lobby}_' || i FROM generate_series(1,17) i RETURNING id"))?;
    let ids: Vec<u64> = ids
        .lines()
        .map(str::parse)
        .collect::<std::result::Result<_, _>>()?;
    ensure!(ids.len() == 17);
    let row = |id: u64| add(&key, json!({"account_id":id}));
    for id in &ids[..16] {
        rpc(g, "lobby.invite", row(*id), t)?;
    }
    ensure!(rpc(g, "lobby.invite", row(ids[0]), t)? == json!({"invited":false}));
    deny(g, "lobby.invite", row(ids[16]), t, 409)?;
    rpc(g, "lobby.leave", key.clone(), t)?;
    for table in ["lobbies", "lobby_members", "lobby_invites"] {
        ensure!(
            s.sql(&format!(
                "SELECT count(*) FROM keldryon.{table} WHERE lobby_id={lobby}"
            ))? == "0"
        );
    }
    Ok(())
}
