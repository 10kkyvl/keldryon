//! An item grant and its winning move commit together. Replaying the move or
//! earning a second victory must not grant another first-win item.
use super::*;

pub(super) struct State {
    other: String,
    winner: String,
    finish: Value,
}
fn settings() -> Value {
    json!({"region":"dual","turn_seconds":60})
}
fn pin(g: &Game, t: &str) -> Result<()> {
    ensure!(
        rpc(g, "inventory.list", json!({}), t)?["items"]
            == json!([{"item":"victory_pin","quantity":1}])
    );
    Ok(())
}
pub(super) fn run(s: &Suite, g: &Game) -> Result<State> {
    let [first, second, other] = players(g)?;
    let (a, b, out) = (token(&first)?, token(&second)?, token(&other)?);
    for ruleset in [json!("unknown"), json!({"stride":null})] {
        deny(
            g,
            "queue.join",
            add(&settings(), json!({"ruleset":ruleset})),
            a,
            400,
        )?;
    }
    let alternate = add(&settings(), json!({"ruleset":"stride"}));
    let legacy = rpc(g, "queue.join", settings(), out)?;
    ensure!(rpc(g, "queue.join", alternate.clone(), a)?["state"] == "queued");
    let ready = rpc(g, "queue.join", alternate, b)?;
    ensure!(ready["state"] == "ready" && rpc(g, "match.current", json!({}), out)? == legacy);
    rpc(
        g,
        "queue.cancel",
        json!({"queue_id":legacy["queue_id"]}),
        out,
    )?;
    let key = json!({"match_id":ready["match_id"]});
    ensure!(rpc(g, "match.rules", key.clone(), b)? == json!({"ruleset":"stride"}));
    deny(g, "match.rules", key.clone(), out, 404)?;
    let accept = |t| rpc(g, "match.ready", add(&key, json!({"accept":true})), t);
    accept(a)?;
    let start = accept(b)?;
    let cmd = add(&key, json!({"version":0,"take":3}));
    deny(
        g,
        "match.move",
        add(&cmd, json!({"player_id":first["id"]})),
        b,
        400,
    )?;
    deny(g, "match.move", add(&cmd, json!({"take":2})), a, 409)?;
    ensure!(rpc(g, "match.get", key.clone(), b)? == start);
    ensure!(
        array(&rpc(g, "inventory.catalog", json!({}), a)?["items"])?
            .contains(&json!({"item":"victory_pin","title":"Victory pin"}))
    );
    rpc(
        g,
        "profile.put",
        json!({"owner_id":second["id"],"version":0,"data":{"first_win":true,"victory_pin":7}}),
        b,
    )?;
    deny(g, "inventory.grant", json!({"item":"victory_pin"}), b, 404)?;
    for t in [a, b] {
        ensure!(rpc(g, "inventory.list", json!({}), t)?["items"] == json!([]));
        ensure!(rpc(g, "inventory.history", json!({}), t)?["grants"] == json!([]));
        ensure!(rpc(g, "wallet.get", json!({}), t)? == json!({"coins":0}));
    }
    let mut last = start;
    for (version, t) in [a, b, a].into_iter().enumerate() {
        last = rpc(g, "match.move", add(&cmd, json!({"version":version})), t)?;
        ensure!(last["remaining"] == 9 - 3 * version);
    }
    let finish = add(&cmd, json!({"version":3}));
    s.sql("ALTER TABLE keldryon.item_grants ADD CONSTRAINT reject_grant CHECK (false) NOT VALID")?;
    deny(g, "match.move", finish.clone(), b, 400)?;
    ensure!(rpc(g, "match.get", key, b)? == last);
    for op in ["wallet.history", "inventory.list"] {
        ensure!(rpc(g, op, json!({}), b)?["items"] == json!([]));
    }
    s.sql("ALTER TABLE keldryon.item_grants DROP CONSTRAINT reject_grant")?;
    let attempts = race::<2>(|_| g.call_any("match.move", finish.clone(), Some(b), &[200, 409]))?;
    ensure!(
        attempts
            .iter()
            .filter(|v| v["winner_id"] == second["id"])
            .count()
            == 1
            && attempts.iter().filter(|v| v["error"] == "conflict").count() == 1
    );
    pin(g, b)?;
    deny(
        g,
        "inventory.list",
        json!({"account_id":second["id"]}),
        a,
        400,
    )?;
    ensure!(rpc(g, "inventory.list", json!({}), a)?["items"] == json!([]));
    Ok(State {
        other: a.into(),
        winner: b.into(),
        finish,
    })
}
pub(super) fn after(g: &Game, state: State) -> Result<()> {
    let State {
        other,
        winner,
        finish,
    } = state;
    let (a, b) = (other.as_str(), winner.as_str());
    deny(g, "match.move", finish.clone(), b, 409)?;
    ensure!(rpc(g, "wallet.get", json!({}), b)?["coins"] == 10);
    let history = || rpc(g, "inventory.history", json!({}), b);
    let grants = history()?;
    let at = &grants["grants"][0]["granted_at"];
    ensure!(
        num(at)? > 0
            && grants["grants"]
                == json!([{"item":"victory_pin","quantity":1,
        "achievement":"first_win","match_id":finish["match_id"],"granted_at":at}])
    );
    ensure!(rpc(g, "queue.join", settings(), a)?["state"] == "queued");
    let key = json!({"match_id":rpc(g,"queue.join",settings(),b)?["match_id"]});
    ensure!(rpc(g, "match.rules", key.clone(), b)? == json!({"ruleset":"sparks"}));
    for t in [a, b] {
        rpc(g, "match.ready", add(&key, json!({"accept":true})), t)?;
    }
    for (version, take) in [3, 2, 3, 2, 1, 1].into_iter().enumerate() {
        rpc(
            g,
            "match.move",
            add(&key, json!({"version":version,"take":take})),
            [a, b][version % 2],
        )?;
    }
    ensure!(rpc(g, "wallet.get", json!({}), b)?["coins"] == 20);
    ensure!(
        rpc(g, "leaderboard.me", json!({}), b)?["score"] == 2
            && history()?["grants"] == grants["grants"]
    );
    pin(g, b)?;
    println!("Rules, inventory and restart OK");
    Ok(())
}
