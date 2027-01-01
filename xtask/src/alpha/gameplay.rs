//! Queue races, authoritative turns, reconnects, expiry and award rollback.
use super::*;

fn fast() -> Value {
    json!({"region":"duel-1","turn_seconds":60})
}

fn idle() -> Value {
    json!({"state":"idle","match_id":null,"queue_id":null,"region":null,"turn_seconds":null,"expires_at":null})
}

fn current(g: &Game, t: &str) -> Result<Value> {
    rpc(g, "match.current", json!({}), t)
}

fn cancel(g: &Game, t: &str, ticket: &Value) -> Result<bool> {
    rpc(g, "queue.cancel", json!({"queue_id":ticket["queue_id"]}), t)?["cancelled"]
        .as_bool()
        .context("Missing cancellation flag")
}

fn queue(g: &Game, id: &Value, [a, b, c]: [&str; 3]) -> Result<Value> {
    g.call("match.current", json!({}), None, 401)?;
    deny(g, "match.current", json!({"id":id}), c, 400)?;
    for region in ["", "A", "3abc", "x y", &"a".repeat(17), "я"] {
        deny(
            g,
            "queue.join",
            add(&fast(), json!({"region":region})),
            a,
            400,
        )?;
    }
    for change in [json!({"turn_seconds":1}), json!({"wins":1})] {
        deny(g, "queue.join", add(&fast(), change), a, 400)?;
    }
    for gap in array(&json!([-1, null, true, 9007199254740992u64]))? {
        deny(
            g,
            "queue.join",
            add(&fast(), json!({"max_win_gap":gap})),
            a,
            400,
        )?;
    }
    for n in [0i64, -1, 1 << 53] {
        deny(g, "match.get", json!({"match_id":n}), a, 400)?;
        deny(g, "match.route", json!({"match_id":n}), a, 400)?;
        deny(g, "queue.cancel", json!({"queue_id":n}), a, 400)?;
    }
    ensure!(current(g, a)? == idle());
    let waiting = rpc(g, "queue.join", fast(), a)?;
    ensure!(waiting == current(g, a)? && waiting["state"] == "queued");
    ensure!(waiting["region"] == fast()["region"] && waiting["turn_seconds"] == 60);
    deny(g, "queue.join", fast(), a, 409)?;
    ensure!(!cancel(g, c, &waiting)?);
    let elsewhere = rpc(g, "queue.join", add(&fast(), json!({"region":"duel-2"})), b)?;
    let slower = rpc(
        g,
        "queue.join",
        add(&fast(), json!({"turn_seconds":300})),
        c,
    )?;
    ensure!(elsewhere["state"] == "queued" && slower["state"] == "queued");
    ensure!(
        current(g, a)? == waiting
            && cancel(g, b, &elsewhere)?
            && !cancel(g, b, &elsewhere)?
            && cancel(g, c, &slower)?
    );

    // Two contenders for one ticket must produce exactly one match.
    let [left, right] = race(|i| rpc(g, "queue.join", fast(), [b, c][i]))?;
    let (matched, unmatched) = if left["state"] == "ready" {
        ensure!(right["state"] == "queued");
        (b, c)
    } else {
        ensure!(left["state"] == "queued" && right["state"] == "ready");
        (c, b)
    };
    ensure!(current(g, a)? == current(g, matched)?);
    ensure!(!cancel(g, a, &waiting)? && cancel(g, unmatched, &current(g, unmatched)?)?);
    let key = json!({"match_id":current(g,a)?["match_id"]});
    let declined = rpc(
        g,
        "match.ready",
        add(&key, json!({"accept":false})),
        matched,
    )?;
    ensure!(declined["state"] == "declined" && declined["winner_id"].is_null());
    ensure!(rpc(g, "match.get", key.clone(), a)? == declined);
    deny(g, "match.ready", add(&key, json!({"accept":true})), a, 409)?;
    ensure!(current(g, a)? == idle() && current(g, matched)? == idle());
    let fresh = rpc(g, "queue.join", fast(), a)?;
    ensure!(!cancel(g, a, &waiting)? && current(g, a)? == fresh);
    let pair = rpc(g, "queue.join", fast(), b)?;
    ensure!(pair["state"] == "ready" && pair == current(g, a)?);
    Ok(pair)
}

fn ready(g: &Game, pair: &Value, [first, second, other]: &[Value; 3]) -> Result<()> {
    let (a, b, c) = (token(first)?, token(second)?, token(other)?);
    let key = json!({"match_id":pair["match_id"]});
    let accept = add(&key, json!({"accept":true}));
    let body = add(&key, json!({"version":0,"take":3}));
    g.call("match.route", key.clone(), None, 401)?;
    deny(
        g,
        "match.route",
        add(&key, json!({"node":"forged"})),
        a,
        400,
    )?;
    for (op, args) in [
        ("match.get", &key),
        ("match.route", &key),
        ("match.ready", &accept),
        ("match.move", &body),
    ] {
        ensure!(deny(g, op, args.clone(), c, 404)? == json!({"error":"not_found"}));
    }
    deny(g, "match.move", body.clone(), a, 409)?;
    let empty = rpc(g, "match.route", key.clone(), a)?;
    let node = empty["node"].as_str().context("Missing node")?;
    ensure!(
        node.len() == 32
            && node
                .bytes()
                .all(|ch| ch.is_ascii_hexdigit() && !ch.is_ascii_uppercase())
            && ![a, b, c].contains(&node),
        "Unexpected node identity"
    );
    ensure!(empty == json!({"node":node,"owner":null,"epoch":0,"expires_at":null}));
    ensure!(rpc(g, "match.route", key.clone(), b)? == empty);
    deny(g, "queue.join", fast(), a, 409)?;
    let one = rpc(g, "match.ready", accept.clone(), a)?;
    ensure!(one["first_ready"] == true && one["second_ready"] == false);
    ensure!(one["state"] == "ready" && one["expires_at"] == pair["expires_at"]);
    let route = rpc(g, "match.route", key.clone(), b)?;
    ensure!(route["owner"] == node && route["epoch"] == 1);
    ensure!((1..num(&one["expires_at"])?).contains(&num(&route["expires_at"])?));
    deny(g, "match.route", key.clone(), c, 404)?;
    deny(g, "match.ready", add(&accept, json!({"epoch":1})), a, 400)?;
    deny(g, "match.move", add(&body, json!({"owner":node})), a, 400)?;
    ensure!(rpc(g, "match.ready", accept.clone(), a)? == one);
    let renewed = rpc(g, "match.route", key.clone(), a)?;
    ensure!(renewed["epoch"] == 1 && num(&renewed["expires_at"])? >= num(&route["expires_at"])?);
    deny(g, "match.move", body.clone(), a, 409)?;
    let game = rpc(g, "match.ready", accept.clone(), b)?;
    ensure!(game["first_id"] == first["id"] && game["turn_id"] == first["id"]);
    ensure!(game["second_id"] == second["id"] && game["state"] == "playing");
    ensure!(game["version"] == 0 && game["last_take"] == 0 && game["remaining"] == 12);
    ensure!(num(&game["expires_at"])? > num(&pair["expires_at"])?);
    deny(g, "match.ready", accept, a, 409)?;
    deny(g, "queue.join", fast(), b, 409)?;
    deny(g, "match.move", body.clone(), b, 409)?;
    for take in array(&json!([0, 4, 1.5, true]))? {
        deny(g, "match.move", add(&body, json!({"take":take})), a, 400)?;
    }
    for field in ["winner_id", "actor", "points", "remaining"] {
        let mut invalid = body.clone();
        invalid[field] = first["id"].clone();
        deny(g, "match.move", invalid, a, 400)?;
    }
    ensure!(
        rpc(g, "match.get", key, b)? == game,
        "Refused move changed the game"
    );
    Ok(())
}

fn play(g: &Game, pair: &Value, first: &Value, second: &Value) -> Result<()> {
    let (a, b) = (token(first)?, token(second)?);
    let key = json!({"match_id":pair["match_id"]});
    let body = add(&key, json!({"version":0,"take":3}));
    let mut game = rpc(g, "match.move", body.clone(), a)?;
    ensure!(game["remaining"] == 9 && game["turn_id"] == second["id"]);
    deny(g, "match.move", add(&body, json!({"version":1})), b, 409)?;
    deny(g, "match.move", add(&body, json!({"take":2})), b, 409)?;
    let login = login(g, second)?;
    let fresh = token(&login)?;
    ensure!(
        current(g, fresh)? == current(g, a)? && rpc(g, "match.get", key.clone(), fresh)? == game
    );
    for (version, t, take) in [(1, fresh, 2), (2, a, 3), (3, b, 2), (4, a, 1)] {
        let body = add(&key, json!({"version":version,"take":take}));
        game = rpc(g, "match.move", body, t)?;
        ensure!(game["version"] == version + 1 && game["last_take"] == take);
    }
    ensure!(game["remaining"] == 1 && game["winner_id"].is_null());
    let last = add(&key, json!({"version":5,"take":1}));
    deny(g, "match.move", add(&last, json!({"take":2})), b, 409)?;
    let replies =
        race::<2>(|i| g.call_any("match.move", last.clone(), Some([b, fresh][i]), &[200, 409]))?;
    let done = rpc(g, "match.get", key.clone(), a)?;
    ensure!(replies.contains(&done) && replies.contains(&json!({"error":"conflict"})));
    ensure!(done["version"] == 6 && done["state"] == "finished");
    ensure!(done["remaining"] == 0 && done["winner_id"] == second["id"]);
    ensure!(done["turn_id"].is_null() && done["expires_at"].is_null());
    deny(g, "match.move", last, b, 409)?;
    ensure!(current(g, a)? == idle() && current(g, b)? == idle());
    ensure!(rpc(g, "wallet.get", json!({}), b)? == json!({"coins":10}));
    ensure!(rpc(g, "wallet.get", json!({}), a)? == json!({"coins":0}));
    ensure!(rpc(g, "leaderboard.me", json!({}), b)?["score"] == 1);
    let history = rpc(g, "wallet.history", json!({}), b)?;
    let entries = array(&history["items"])?;
    ensure!(entries.len() == 1 && entries[0]["match_id"] == key["match_id"]);

    // A one-win gap must fit both preferences in either arrival order.
    let exact = add(&fast(), json!({"max_win_gap":0}));
    for (left, x, right, y) in [(b, exact.clone(), a, fast()), (a, fast(), b, exact)] {
        let ticket = rpc(g, "queue.join", x, left)?;
        let waiting = rpc(g, "queue.join", y, right)?;
        ensure!(waiting["state"] == "queued");
        ensure!(cancel(g, left, &ticket)? && cancel(g, right, &waiting)?);
    }
    let near = add(&fast(), json!({"max_win_gap":1}));
    rpc(g, "queue.join", near.clone(), a)?;
    let pair = rpc(g, "queue.join", near, b)?;
    ensure!(pair["state"] == "ready");
    rpc(
        g,
        "match.ready",
        json!({"match_id":pair["match_id"],"accept":false}),
        a,
    )?;
    Ok(())
}

fn expiry(s: &Suite, g: &Game) -> Result<()> {
    let [left, right, banned] = players(g)?;
    let (a, b) = (token(&left)?, token(&right)?);
    let id = num(&banned["id"])?;
    rpc(g, "queue.join", fast(), token(&banned)?)?;
    s.sql(&format!(
        "UPDATE keldryon.accounts SET disabled=true WHERE id={id}"
    ))?;
    let ticket = rpc(g, "queue.join", fast(), a)?;
    ensure!(
        ticket["state"] == "queued"
            && s.sql(&format!(
                "SELECT count(*) FROM keldryon.game_queue WHERE account_id={id}"
            ))? == "0"
    );
    s.sql(&format!(
        "UPDATE keldryon.game_queue SET deadline=statement_timestamp() WHERE queue_id={}",
        num(&ticket["queue_id"])?
    ))?;
    ensure!(current(g, a)? == idle());
    ensure!(rpc(g, "queue.join", fast(), b)?["state"] == "queued");
    let key = json!({"match_id":rpc(g,"queue.join",fast(),a)?["match_id"]});
    let accept = add(&key, json!({"accept":true}));
    rpc(g, "match.ready", accept.clone(), a)?;
    let expire = |key: &Value| {
        s.sql(&format!(
            "UPDATE keldryon.matches SET deadline=statement_timestamp() WHERE match_id={}",
            num(&key["match_id"])?
        ))
    };
    expire(&key)?;
    deny(g, "match.ready", accept, b, 409)?;
    ensure!(rpc(g, "match.get", key, b)?["state"] == "expired" && current(g, a)? == idle());

    let start = || -> Result<Value> {
        rpc(g, "queue.join", fast(), a)?;
        let key = json!({"match_id":rpc(g,"queue.join",fast(),b)?["match_id"]});
        let replies = race::<2>(|i| {
            rpc(
                g,
                "match.ready",
                add(&key, json!({"accept":true})),
                [a, b][i],
            )
        })?;
        ensure!(
            replies.iter().any(|r| r["state"] == "playing")
                && replies.iter().any(|r| r["state"] == "ready")
        );
        Ok(key)
    };
    let key = start()?;
    expire(&key)?;
    deny(
        g,
        "match.move",
        add(&key, json!({"version":0,"take":1})),
        a,
        409,
    )?;
    ensure!(rpc(g, "match.get", key, a)?["state"] == "expired");
    ensure!(rpc(g, "wallet.get", json!({}), b)? == json!({"coins":0}));

    let key = start()?;
    let id = num(&key["match_id"])?;
    for (v, take) in [3, 2, 3, 1].into_iter().enumerate() {
        rpc(
            g,
            "match.move",
            add(&key, json!({"version":v,"take":take})),
            [a, b][v % 2],
        )?;
    }
    let before = rpc(g, "match.get", key.clone(), b)?;
    let active = rpc(g, "match.route", key.clone(), b)?;
    ensure!(active["owner"] == active["node"]);
    s.sql(&format!(
        "UPDATE keldryon.match_leases SET expires_at=statement_timestamp() WHERE match_id={id}"
    ))?;
    let expired = add(&active, json!({"owner":null,"expires_at":null}));
    ensure!(rpc(g, "match.route", key.clone(), a)? == expired);
    let last = add(&key, json!({"version":4,"take":3}));
    deny(g, "match.move", add(&last, json!({"version":3})), a, 409)?;
    ensure!(rpc(g, "match.route", key.clone(), b)? == expired);
    let unchanged = || -> Result<()> {
        ensure!(
            rpc(g, "match.get", key.clone(), b)? == before,
            "Failed award changed the match"
        );
        ensure!(
            rpc(g, "match.route", key.clone(), b)? == expired,
            "Failed award changed ownership"
        );
        ensure!(rpc(g, "wallet.get", json!({}), a)? == json!({"coins":0}));
        Ok(())
    };

    // A rejected ledger insert must also roll back the winning turn.
    s.sql(&format!("ALTER TABLE keldryon.wallet_ledger ADD CONSTRAINT test_reject_award CHECK (match_id <> {id})"))?;
    deny(g, "match.move", last.clone(), a, 400)?;
    unchanged()?;
    s.sql("ALTER TABLE keldryon.wallet_ledger DROP CONSTRAINT test_reject_award")?;

    // Change the lease epoch during the award without relying on timing.
    s.sql(
        "CREATE FUNCTION keldryon.test_fence() RETURNS trigger LANGUAGE plpgsql AS $$
        BEGIN
            UPDATE keldryon.match_leases SET epoch=epoch+1 WHERE match_id=NEW.match_id;
            RETURN NEW;
        END;
        $$;
        CREATE TRIGGER test_fence AFTER INSERT ON keldryon.wallet_ledger
        FOR EACH ROW EXECUTE FUNCTION keldryon.test_fence();",
    )?;
    ensure!(deny(g, "match.move", last.clone(), a, 409)? == json!({"error":"not_owner"}));
    unchanged()?;
    s.sql("DROP TRIGGER test_fence ON keldryon.wallet_ledger")?;
    s.sql("DROP FUNCTION keldryon.test_fence()")?;
    ensure!(rpc(g, "match.move", last, a)?["state"] == "finished");
    ensure!(rpc(g, "match.route", key, b)?["epoch"] == num(&active["epoch"])? + 1);
    ensure!(rpc(g, "wallet.get", json!({}), a)? == json!({"coins":10}));

    s.sql(
        "WITH players AS (
            INSERT INTO keldryon.accounts(name)
            SELECT 'capacity_' || n FROM generate_series(1, 512) n
            RETURNING id
        )
        INSERT INTO keldryon.game_queue(account_id, region, turn_seconds, wins, max_win_gap)
        SELECT id, 'test', 60, id, 0 FROM players",
    )?;
    ensure!(deny(g, "queue.join", fast(), b, 429)? == json!({"error":"queue_full"}));
    ensure!(current(g, b)? == idle());
    s.sql("DELETE FROM keldryon.accounts WHERE name IN (SELECT 'capacity_' || n FROM generate_series(1, 512) n)")?;
    Ok(())
}

pub(super) fn run(s: &Suite, g: &Game) -> Result<()> {
    let accounts = players::<3>(g)?;
    let pair = queue(
        g,
        &accounts[0]["id"],
        [
            token(&accounts[0])?,
            token(&accounts[1])?,
            token(&accounts[2])?,
        ],
    )?;
    ready(g, &pair, &accounts)?;
    play(g, &pair, &accounts[0], &accounts[1])?;
    expiry(s, g)
}
