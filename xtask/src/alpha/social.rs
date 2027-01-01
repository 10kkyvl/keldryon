//! Private groups, bounded history, moderation and concurrent changes.
use super::*;
use std::time::Instant;

fn player(p: &Value) -> Value {
    json!({"player_id":p["id"]})
}

fn change(g: &Game, op: &str, body: &Value, t: &str, expected: bool) -> Result<()> {
    ensure!(
        rpc(g, op, body.clone(), t)?["changed"] == expected,
        "Unexpected {op} result"
    );
    Ok(())
}

fn once(g: &Game, op: &str, body: &Value, t: &str) -> Result<()> {
    let outcomes = race::<2>(|_| rpc(g, op, body.clone(), t))?;
    for expected in [false, true] {
        ensure!(
            outcomes.iter().any(|o| o["changed"] == expected),
            "Expected exactly one {op} transition"
        );
    }
    Ok(())
}

fn notices(g: &Game, t: &str) -> Result<Value> {
    rpc(g, "notification.list", json!({}), t)
}
fn friends(g: &Game, t: &str) -> Result<Value> {
    Ok(rpc(g, "friend.list", json!({}), t)?["players"].clone())
}

fn groups(g: &Game) -> Result<()> {
    let [alice, bob, outsider] = players(g)?;
    let (a, b, x) = (token(&alice)?, token(&bob)?, token(&outsider)?);
    let (to_a, to_b, to_x) = (player(&alice), player(&bob), player(&outsider));
    let name = bob["name"].as_str().context("Missing name")?;
    let lookup = json!({"name":name});
    g.call("friend.find", lookup.clone(), None, 401)?;
    let found = rpc(g, "friend.find", lookup, a)?;
    ensure!(found == json!({"id":bob["id"],"name":name}));
    let mut short = name.to_owned();
    short.pop().context("Empty player name")?;
    for value in [name.to_uppercase(), short, "%".into()] {
        deny(g, "friend.find", json!({"name":value}), a, 404)?;
    }
    for id in [json!(0), json!(-1), json!(1u64 << 53), alice["id"].clone()] {
        deny(g, "friend.request", json!({"player_id":id}), a, 400)?;
    }
    deny(
        g,
        "friend.request",
        json!({"player_id":(1u64<<53)-1}),
        a,
        404,
    )?;
    once(g, "friend.request", &to_b, a)?;
    deny(g, "friend.request", to_a.clone(), b, 409)?;
    change(g, "friend.accept", &to_b, a, false)?;
    change(g, "friend.accept", &to_a, x, false)?;
    ensure!(friends(g, a)? == json!([add(&found, json!({"state":"outgoing"}))]));
    ensure!(friends(g, b)?[0]["state"] == "incoming" && friends(g, x)? == json!([]));
    let inbox = notices(g, b)?;
    let ack = json!({"id":inbox["notifications"][0]["id"]});
    ensure!(
        inbox["unread"] == 1
            && inbox["notifications"]
                == json!([add(
                    &ack,
                    json!({
                        "kind":"friend.request","sender_id":alice["id"],"group_id":null,"unread":true
                    })
                )])
    );
    change(g, "notification.ack", &ack, x, false)?;
    ensure!(notices(g, b)? == inbox);
    once(g, "notification.ack", &ack, b)?;
    ensure!(notices(g, b)?["unread"] == 0);
    change(g, "friend.decline", &to_a, b, true)?;
    ensure!(friends(g, a)? == json!([]) && friends(g, b)? == json!([]));
    rpc(g, "friend.request", to_b.clone(), a)?;
    once(g, "friend.accept", &to_a, b)?;
    for t in [a, b] {
        ensure!(friends(g, t)?[0]["state"] == "friend");
    }
    let accepted = notices(g, a)?;
    ensure!(accepted["unread"] == 1 && accepted["notifications"][0]["kind"] == "friend.accept");
    change(g, "friend.decline", &to_a, b, false)?;

    for invalid in [" ", "test\0", &"é".repeat(33)] {
        deny(g, "group.create", json!({"name":invalid}), a, 400)?;
    }
    let group = rpc(g, "group.create", json!({"name":"Local team"}), a)?;
    let invite = add(&group, to_b.clone());
    for target in [&to_a, &to_x] {
        deny(g, "group.invite", add(&group, target.clone()), a, 403)?;
    }
    deny(g, "group.invite", invite.clone(), x, 403)?;
    deny(g, "group.leave", group.clone(), a, 403)?;
    deny(g, "group.kick", add(&group, to_a.clone()), a, 403)?;
    once(g, "group.invite", &invite, a)?;
    ensure!(notices(g, b)?["notifications"][0]["kind"] == "group.invite");
    let pending = add(
        &group,
        json!({"owner_id":alice["id"],"name":"Local team","invited":true}),
    );
    let listed =
        |t: &str| -> Result<Value> { Ok(rpc(g, "group.list", json!({}), t)?["groups"].clone()) };
    ensure!(listed(b)? == json!([pending]) && listed(x)? == json!([]));
    ensure!(rpc(g, "group.members", group.clone(), a)?["members"][1]["invited"] == true);
    let messages = |t: &str| -> Result<Vec<Value>> {
        Ok(array(&rpc(g, "chat.list", group.clone(), t)?["messages"])?.to_vec())
    };
    let denied = |t: &str| -> Result<()> {
        for op in ["group.members", "chat.list"] {
            deny(g, op, group.clone(), t, 403)?;
        }
        deny(
            g,
            "chat.send",
            add(&group, json!({"text":"outside"})),
            t,
            403,
        )?;
        Ok(())
    };
    rpc(
        g,
        "chat.send",
        add(&group, json!({"text":"before join"})),
        a,
    )?;
    let private = rpc(g, "group.create", json!({"name":"Local team"}), x)?;
    rpc(
        g,
        "chat.send",
        add(&private, json!({"text":"other group"})),
        x,
    )?;
    denied(b)?;
    denied(x)?;
    deny(g, "chat.list", private.clone(), a, 403)?;
    ensure!(rpc(g, "chat.list", private.clone(), x)?["messages"][0]["text"] == "other group");
    deny(g, "group.accept", group.clone(), x, 403)?;
    change(g, "group.decline", &group, b, true)?;
    deny(g, "group.accept", group.clone(), b, 403)?;

    // Ending a friendship preserves the pending invitation and eventual membership.
    let owner_inbox = notices(g, a)?;
    let before = notices(g, b)?;
    change(g, "group.invite", &invite, a, true)?;
    let invited = notices(g, b)?;
    let event = &invited["notifications"][0];
    ensure!(
        event["kind"] == "group.invite"
            && event["sender_id"] == alice["id"]
            && event["group_id"] == group["group_id"]
    );
    ensure!(array(&invited["notifications"])?.get(1..) == Some(array(&before["notifications"])?));
    change(g, "friend.remove", &to_a, b, true)?;
    ensure!(friends(g, a)? == json!([]) && friends(g, b)? == json!([]));
    deny(g, "group.invite", invite.clone(), x, 403)?;
    change(g, "group.invite", &invite, a, false)?;
    ensure!(
        notices(g, b)? == invited
            && notices(g, a)? == owner_inbox
            && listed(b)? == json!([pending])
    );
    denied(b)?;
    once(g, "group.accept", &group, b)?;
    change(g, "group.invite", &invite, a, false)?;
    let accepted = notices(g, a)?;
    let event = &accepted["notifications"][0];
    ensure!(
        event["kind"] == "group.accept"
            && event["sender_id"] == bob["id"]
            && event["group_id"] == group["group_id"]
    );
    ensure!(
        array(&accepted["notifications"])?.get(1..) == Some(array(&owner_inbox["notifications"])?)
    );
    ensure!(notices(g, b)? == invited && messages(b)?.is_empty() && messages(a)?.len() == 1);
    ensure!(array(&rpc(g, "group.members", group.clone(), b)?["members"])?.len() == 2);
    deny(g, "group.disband", group.clone(), b, 403)?;
    deny(g, "group.kick", add(&group, to_a.clone()), b, 403)?;
    deny(g, "group.invite", add(&group, to_x), b, 403)?;
    for text in ["", "  ", "hello\n", &"é".repeat(513)] {
        deny(g, "chat.send", add(&group, json!({"text":text})), b, 400)?;
    }
    deny(
        g,
        "chat.send",
        add(&group, json!({"text":"hi","sender_id":alice["id"]})),
        b,
        400,
    )?;
    deny(g, "chat.list", add(&group, json!({"after":-1})), b, 400)?;
    let text = "é".repeat(512);
    let sent = rpc(g, "chat.send", add(&group, json!({"text":text})), b)?;
    let received = messages(a)?.pop().context("Missing group message")?;
    ensure!(num(&received["sent_at"])? > 0);
    ensure!(
        received
            == add(
                &sent,
                json!({"sender_id":bob["id"],"text":text,"sent_at":received["sent_at"]})
            )
    );
    ensure!(messages(b)? == [received]);
    ensure!(
        rpc(g, "chat.list", add(&group, json!({"after":sent["id"]})), b)?["messages"] == json!([])
    );
    ensure!(notices(g, x)?["notifications"] == json!([]));
    change(g, "group.leave", &group, b, true)?;
    denied(b)?;
    deny(g, "group.invite", invite.clone(), a, 403)?;
    ensure!(listed(b)? == json!([]) && notices(g, b)? == invited);
    change(g, "friend.request", &to_b, a, true)?;
    change(g, "friend.accept", &to_a, b, true)?;
    rpc(g, "group.invite", invite.clone(), a)?;
    rpc(g, "group.accept", group.clone(), b)?;
    ensure!(messages(b)?.is_empty());
    let [kick, send] = race(|i| {
        if i == 0 {
            rpc(g, "group.kick", invite.clone(), a)
        } else {
            g.call_any(
                "chat.send",
                add(&group, json!({"text":"last"})),
                Some(b),
                &[200, 403],
            )
        }
    })?;
    ensure!(kick["changed"] == true);
    denied(b)?;
    ensure!(
        (messages(a)?.last().context("Missing chat history")?["text"] == "last")
            == send.get("id").is_some()
    );
    ensure!(notices(g, b)?["notifications"][0]["kind"] == "group.kick");
    for i in 0..51 {
        rpc(
            g,
            "chat.send",
            add(&group, json!({"text":i.to_string()})),
            a,
        )?;
    }
    let history = messages(a)?;
    ensure!(
        history.len() == 50
            && history
                .iter()
                .zip((1..=50).map(|i| i.to_string()))
                .all(|(m, expected)| m["text"].as_str() == Some(expected.as_str()))
    );
    change(g, "group.disband", &group, a, true)?;
    denied(a)?;
    ensure!(array(&rpc(g, "chat.list", private, x)?["messages"])?.len() == 1);
    ensure!(
        array(&notices(g, b)?["notifications"])?
            .iter()
            .all(|n| n["group_id"].is_null())
    );
    change(g, "friend.remove", &to_a, b, true)?;
    ensure!(friends(g, a)? == json!([]) && friends(g, b)? == json!([]));

    let requests = [(&to_a, b), (&to_b, a)];
    let results = race::<2>(|i| {
        g.call_any(
            "friend.request",
            requests[i].0.clone(),
            Some(requests[i].1),
            &[200, 409],
        )
    })?;
    ensure!(results.iter().filter(|r| r["changed"] == true).count() == 1);
    let mut states = [
        friends(g, a)?[0]["state"].clone(),
        friends(g, b)?[0]["state"].clone(),
    ];
    states.sort_by_key(|s| s == "outgoing");
    ensure!(states == [json!("incoming"), json!("outgoing")]);
    rpc(g, "friend.remove", to_b.clone(), a)?;
    rpc(g, "friend.remove", to_a, b)?;
    for _ in 0..65 {
        rpc(g, "friend.request", to_b.clone(), a)?;
        rpc(g, "friend.remove", to_b.clone(), a)?;
    }
    let notices = notices(g, b)?;
    ensure!(notices["unread"] == 64 && array(&notices["notifications"])?.len() == 64);
    for i in 0..15 {
        rpc(g, "group.create", json!({"name":i.to_string()}), a)?;
    }
    let results =
        race::<2>(|_| g.call_any("group.create", json!({"name":"last"}), Some(a), &[200, 409]))?;
    ensure!(
        results
            .iter()
            .filter(|r| r.get("group_id").is_some())
            .count()
            == 1
    );
    ensure!(array(&listed(a)?)?.len() == 16);
    Ok(())
}

fn disabled_target(s: &Suite, g: &Game) -> Result<()> {
    let [sender, target] = players(g)?;
    let (a, b) = (token(&sender)?, token(&target)?);
    let id = num(&target["id"])?;
    let to_b = player(&target);
    let reject = |op: &str, body: &Value, status: u16, code: &str| -> Result<()> {
        let before = notices(g, b)?;
        let rejected = s.blocked(
            7,
            &format!("PERFORM id FROM keldryon.accounts WHERE id={id} FOR UPDATE;"),
            &format!("UPDATE keldryon.accounts SET disabled=true WHERE id={id};"),
            || deny(g, op, body.clone(), a, status),
        )?;
        ensure!(rejected == json!({"error":code}));
        // Change only the flag so that the fixture's sessions survive the reset.
        s.sql(&format!(
            "UPDATE keldryon.accounts SET disabled=false WHERE id={id}"
        ))?;
        ensure!(notices(g, b)? == before);
        Ok(())
    };
    reject("friend.request", &to_b, 404, "not_found")?;
    ensure!(friends(g, a)? == json!([]) && friends(g, b)? == json!([]));
    change(g, "friend.request", &to_b, a, true)?;
    change(g, "friend.accept", &player(&sender), b, true)?;
    let group = rpc(g, "group.create", json!({"name":"Team"}), a)?;
    let invite = add(&group, to_b);
    reject("group.invite", &invite, 403, "forbidden")?;
    ensure!(rpc(g, "group.list", json!({}), b)?["groups"] == json!([]));
    change(g, "group.invite", &invite, a, true)?;
    reject("group.invite", &invite, 403, "forbidden")?;
    change(g, "group.accept", &group, b, true)
}

fn revoke_during_review(s: &Suite, g: &Game, staff: &Value, decision: &Value) -> Result<()> {
    // Advance only after PostgreSQL sees the owner's deletion waiting on
    // the same reviewer that already holds the service and grant locks.
    s.blocked(
        7,
        "LOCK TABLE keldryon.chat_reports IN ACCESS EXCLUSIVE MODE;",
        r#"
        WHILE NOT EXISTS (
            SELECT FROM pg_locks reviewer JOIN pg_locks owner
              ON reviewer.pid = ANY(pg_blocking_pids(owner.pid))
            WHERE reviewer.locktype='advisory' AND reviewer.granted
              AND reviewer.classid=384271 AND reviewer.objid=7 AND reviewer.objsubid=2
              AND owner.relation='keldryon.staff'::regclass AND owner.mode='RowExclusiveLock'
        ) LOOP
            IF clock_timestamp() > deadline THEN RAISE EXCEPTION 'Missing staff wait'; END IF;
            PERFORM pg_sleep(0.01);
        END LOOP;"#,
        || {
            thread::scope(|scope| {
                let review =
                    scope.spawn(|| rpc(g, "admin.resolve", decision.clone(), token(staff)?));
                let deadline = Instant::now() + Duration::from_secs(4);
                while s.sql("SELECT pg_try_advisory_xact_lock(384271, 7)")? == "t" {
                    ensure!(
                        !review.is_finished() && Instant::now() < deadline,
                        "Reviewer did not reach lock"
                    );
                    thread::sleep(Duration::from_millis(10));
                }
                change(
                    g,
                    "admin.revoke_staff",
                    &json!({"id":staff["id"]}),
                    &s.admin,
                    true,
                )?;
                let reviewed = review
                    .join()
                    .map_err(|_| anyhow!("Review did not complete"))??;
                ensure!(reviewed == json!({"changed":true}));
                Ok(reviewed)
            })
        },
    )?;
    Ok(())
}

fn moderation(s: &Suite, g: &Game) -> Result<()> {
    let [owner, reader, peer, outside] = players(g)?;
    let (a, b, c, x) = (
        token(&owner)?,
        token(&reader)?,
        token(&peer)?,
        token(&outside)?,
    );
    let key = &s.admin;
    let (to_a, to_b) = (player(&owner), player(&reader));
    let team = rpc(g, "group.create", json!({"name":"Social"}), a)?;
    let send = |t: &str, text: &str| -> Result<u64> {
        num(&rpc(g, "chat.send", add(&team, json!({"text":text})), t)?["id"])
    };
    let visible = |t: &str| -> Result<Vec<u64>> {
        array(&rpc(g, "chat.list", team.clone(), t)?["messages"])?
            .iter()
            .map(|m| num(&m["id"]))
            .collect()
    };
    let report = |id: u64| add(&team, json!({"message_id":id}));
    let reports =
        || -> Result<Value> { Ok(rpc(g, "admin.reports", json!({}), key)?["reports"].clone()) };

    let early = send(a, "before admission")?;
    for p in [&reader, &peer] {
        rpc(g, "friend.request", player(p), a)?;
        rpc(g, "friend.accept", to_a.clone(), token(p)?)?;
        rpc(g, "group.invite", add(&team, player(p)), a)?;
        rpc(g, "group.accept", team.clone(), token(p)?)?;
    }
    deny(g, "chat.report", report(early), b, 403)?;
    let first = send(a, "visible")?;
    ensure!(visible(b)? == [first]);
    for t in [x, a] {
        deny(g, "chat.report", report(first), t, 403)?;
    }
    deny(
        g,
        "chat.report",
        add(&report(first), json!({"text":"replaced"})),
        b,
        400,
    )?;
    let other = rpc(g, "group.create", json!({"name":"Other"}), b)?;
    deny(
        g,
        "chat.report",
        add(&other, json!({"message_id":first})),
        b,
        403,
    )?;
    ensure!(reports()? == json!([]));
    let results = race::<3>(|i| rpc(g, "chat.report", report(first), [b, b, c][i]))?;
    ensure!(results.iter().all(|r| r == &json!({"received":true})));
    ensure!(
        s.sql(&format!(
            "SELECT count(*) FROM keldryon.chat_reports WHERE message_id={first}"
        ))? == "1"
    );
    let operator = rpc(g, "admin.grant", json!({"role":"operator"}), key)?;
    let support = rpc(g, "admin.grant", json!({"role":"support"}), key)?;
    let op = token(&operator)?;
    let dismiss = json!({"message_id":first,"decision":"dismiss"});
    for (t, status) in [(a, 401), (b, 401), (x, 401), (token(&support)?, 403)] {
        deny(g, "admin.reports", json!({}), t, status)?;
        deny(g, "admin.resolve", dismiss.clone(), t, status)?;
    }
    let result = rpc(g, "admin.reports", json!({}), op)?;
    let entries = &result["reports"];
    ensure!(
        *entries
            == json!([{"message_id":first,"sender_id":owner["id"],"text":"visible","created_at":entries[0]["created_at"]}])
    );
    for expected in [true, false] {
        change(g, "admin.resolve", &dismiss, op, expected)?;
    }
    deny(
        g,
        "admin.resolve",
        add(&dismiss, json!({"decision":"remove"})),
        op,
        409,
    )?;
    ensure!(rpc(g, "chat.report", report(first), b)? == json!({"received":true}));
    ensure!(reports()? == json!([]) && visible(b)? == [first]);

    let second = send(a, "remove me")?;
    rpc(g, "chat.report", report(second), b)?;
    let remove = json!({"message_id":second,"decision":"remove"});
    revoke_during_review(s, g, &operator, &remove)?;
    ensure!(!visible(a)?.contains(&second) && visible(b)? == [first] && visible(c)? == [first]);
    ensure!(
        s.sql(&format!(
            "SELECT body FROM keldryon.group_messages WHERE id={second}"
        ))? == "[removed]"
    );
    deny(g, "chat.report", report(second), b, 403)?;
    change(
        g,
        "admin.revoke_staff",
        &json!({"id":support["id"]}),
        key,
        true,
    )?;
    for t in [token(&support)?, op] {
        deny(g, "admin.reports", json!({}), t, 401)?;
    }
    deny(g, "admin.resolve", remove, op, 401)?;

    // A mute still permits invitations. The peer outside the blocked pair
    // must retain their own view of the group.
    change(g, "chat.mute", &to_a, b, true)?;
    ensure!(visible(b)?.is_empty() && visible(c)?.contains(&first));
    deny(g, "chat.report", report(first), b, 403)?;
    let other = rpc(g, "group.create", json!({"name":"Second group"}), a)?;
    let kicked = add(&other, to_b.clone());
    change(g, "group.invite", &kicked, a, true)?;
    change(g, "group.accept", &other, b, true)?;
    let group = rpc(g, "group.create", json!({"name":"Invitation"}), a)?;
    let invite = add(&group, to_b.clone());
    change(g, "group.invite", &invite, a, true)?;
    let lobby = rpc(g, "lobby.create", json!({"capacity":3}), a)?;
    let seat = add(&lobby, json!({"account_id":reader["id"]}));
    ensure!(rpc(g, "lobby.invite", seat.clone(), a)?["invited"] == true);
    let party = rpc(g, "party.create", json!({"capacity":3}), a)?;
    let invitation = add(&party, to_b.clone());
    change(g, "party.invite", &invitation, a, true)?;
    change(g, "friend.remove", &to_a, b, true)?;
    change(g, "friend.request", &to_b, a, true)?;
    let inboxes = [notices(g, a)?, notices(g, b)?];
    change(g, "chat.unmute", &to_a, b, true)?;
    let prior = send(a, "just before block")?;
    ensure!(visible(b)? == [prior]);
    let [block, racing] = race(|i| {
        if i == 0 {
            rpc(g, "friend.block", to_a.clone(), b)
        } else {
            Ok(json!(send(a, "concurrent")?))
        }
    })?;
    ensure!(block["changed"] == true && visible(c)?.contains(&num(&racing)?));
    change(g, "friend.block", &to_a, b, false)?;
    let blocks = |t: &str| -> Result<Value> {
        Ok(rpc(g, "friend.blocks", json!({}), t)?["players"].clone())
    };
    ensure!(blocks(b)? == json!([add(&to_a, json!({"blocked":true,"muted":false}))]));
    ensure!(blocks(a)? == json!([]));
    ensure!(rpc(g, "lobby.invitations", json!({}), b)?["invitations"] == json!([]));
    ensure!(rpc(g, "party.invitations", json!({}), b)?["invites"] == json!([]));
    deny(g, "party.accept", party.clone(), b, 404)?;
    for (op, body, t) in [
        ("lobby.invite", &seat, a),
        ("party.invite", &invitation, a),
        ("lobby.join", &lobby, b),
        ("friend.accept", &to_a, b),
        ("friend.request", &to_b, a),
        ("friend.request", &to_a, b),
        ("group.invite", &invite, a),
        ("group.accept", &group, b),
    ] {
        deny(g, op, body.clone(), t, 403)?;
    }
    change(g, "group.kick", &kicked, a, true)?;
    deny(g, "group.members", other, b, 403)?;
    let hidden = send(a, "blocked")?;
    let control = send(c, "control")?;
    ensure!(visible(b)? == [control] && visible(c)?.ends_with(&[hidden, control]));
    ensure!([notices(g, a)?, notices(g, b)?] == inboxes);
    deny(g, "chat.report", report(hidden), b, 403)?;
    change(g, "friend.unblock", &to_a, b, true)?;
    ensure!(visible(b)? == [control] && [notices(g, a)?, notices(g, b)?] == inboxes);
    change(g, "friend.accept", &to_a, b, false)?;
    deny(g, "group.accept", group.clone(), b, 403)?;
    deny(g, "lobby.join", lobby, b, 403)?;
    deny(g, "party.accept", party, b, 404)?;
    ensure!(rpc(g, "lobby.invite", seat, a)?["invited"] == true);
    change(g, "friend.request", &to_b, a, true)?;
    ensure!(num(&notices(g, b)?["unread"])? == num(&inboxes[1]["unread"])? + 1);
    let sent = send(a, "new")?;
    ensure!(visible(b)? == [control, sent]);
    rpc(g, "chat.report", report(sent), b)?;
    for i in 0..50 {
        send(a, &i.to_string())?;
    }
    deny(g, "chat.report", report(sent), b, 403)?;
    ensure!(reports()? == json!([]));
    ensure!(
        s.sql(&format!(
            "SELECT count(*) FROM keldryon.message_hides WHERE viewer_id={}",
            num(&reader["id"])?
        ))? == "0"
    );
    let last = visible(b)?.pop().context("Missing final message")?;
    rpc(g, "chat.report", report(last), b)?;
    change(g, "group.disband", &team, a, true)?;
    ensure!(reports()? == json!([]));

    // A retained friendship cannot override a block. The explicit mute
    // survives both players independently clearing their blocks.
    change(g, "friend.accept", &to_a, b, true)?;
    change(g, "friend.block", &to_b, a, true)?;
    change(g, "friend.block", &to_a, b, true)?;
    change(g, "chat.mute", &to_a, b, true)?;
    change(g, "friend.unblock", &to_a, b, true)?;
    ensure!(blocks(b)? == json!([add(&to_a, json!({"blocked":false,"muted":true}))]));
    let before = notices(g, b)?;
    deny(g, "group.invite", invite.clone(), a, 403)?;
    deny(g, "party.invite", invitation.clone(), a, 403)?;
    ensure!(notices(g, b)? == before);
    change(g, "friend.unblock", &to_b, a, true)?;
    change(g, "group.invite", &invite, a, true)?;
    change(g, "party.invite", &invitation, a, true)?;
    change(g, "chat.unmute", &to_a, b, true)?;
    ensure!(blocks(b)? == json!([]));
    Ok(())
}

pub(super) fn run(s: &Suite, g: &Game) -> Result<()> {
    groups(g)?;
    disabled_target(s, g)?;
    moderation(s, g)
}
