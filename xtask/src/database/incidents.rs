//! Project-scoped grants, atomic incident logging and deterministic pagination.
use super::{
    competition::{get, reservation, rows},
    projects::{Projects, nonce},
    recovery::token,
    *,
};
use crate::game::Game;
use serde_json::{Value, json};
use std::collections::BTreeSet;

fn start(g: &Game) -> Result<Value> {
    let (a, b) = (g.register()?, g.register()?);
    let (t, u) = (token(&a)?, token(&b)?);
    let rule = json!({"region":"test","turn_seconds":60,"ruleset":"arena"});
    ensure!(
        get(g, "queue.join", rule.clone(), t)?["state"] == "queued",
        "missing arena ticket"
    );
    let id = get(g, "queue.join", rule, u)?["match_id"].clone();
    let mut state = Value::Null;
    for who in [t, u] {
        state = get(g, "match.ready", json!({"match_id":id,"accept":true}), who)?;
    }
    ensure!(
        state["state"] == "playing" && state["version"] == 0,
        "invalid arena state"
    );
    Ok(json!({"match_id":id}))
}

const LOG: &str = "admin.incidents";

fn services(g: &Game, other: &Game, owner: &str) -> Result<()> {
    let grant = |role: &str| get(g, "admin.grant", json!({"role":role}), owner);
    let dispatch = grant("dispatcher")?;
    let identity = grant("identity")?;
    let (dispatcher, id) = (token(&dispatch)?, token(&identity)?);
    let player = g.register()?;
    let subject = nonce()?;
    let subject = &subject[..32];
    let proof = json!({"subject":subject,"purpose":"link","target_id":player["id"]});
    let job = start(g)?;
    let target = json!({"match_id":job["match_id"],"server":"local"});
    let (allocate, issue) = ("admin.allocate", "admin.identity_proof");
    for (role, op, body) in [(&dispatch, allocate, &target), (&identity, issue, &proof)] {
        let key = Some(token(role)?);
        other.call(op, body.clone(), key, 401)?;
        for blocked in [
            "me",
            "staff",
            "incidents",
            "revoke",
            "limit",
            "drain",
            "rule",
        ] {
            g.call(&format!("admin.{blocked}"), json!({}), key, 403)?;
        }
        g.call("admin.grant", json!({"role":"operator"}), key, 403)?;
        g.call("admin.revoke_staff", json!({"id":role["id"]}), key, 403)?;
        g.call("server.started", job.clone(), key, 401)?;
    }
    g.call(allocate, target.clone(), Some(id), 403)?;
    g.call(issue, proof.clone(), Some(dispatcher), 403)?;
    let ticket = get(g, allocate, target.clone(), dispatcher)?;
    g.call(allocate, target.clone(), Some(dispatcher), 409)?;
    let signed = get(g, issue, proof.clone(), id)?;
    get(
        g,
        "auth.link",
        json!({"provider":"studio","proof":signed["proof"],"secret":player["secret"]}),
        token(&player)?,
    )?;
    let login = json!({"subject":subject,"purpose":"login","target_id":null});
    let rotated = grant("dispatcher")?;
    ensure!(
        get(g, "admin.revoke_staff", json!({"id":dispatch["id"]}), owner)?["changed"] == true,
        "dispatcher not revoked"
    );
    g.call(allocate, target.clone(), Some(dispatcher), 401)?;
    let active = get(g, issue, login.clone(), id)?;
    ensure!(
        g.call(
            "auth.login_external",
            json!({"provider":"studio","proof":active["proof"]}),
            None,
            200
        )?["id"]
            == player["id"],
        "external account mismatch"
    );
    let replacement = grant("identity")?;
    ensure!(
        get(g, "admin.revoke_staff", json!({"id":identity["id"]}), owner)?["changed"] == true,
        "identity not revoked"
    );
    g.call(issue, login.clone(), Some(id), 401)?;
    get(g, issue, login, token(&replacement)?)?;
    let fresh = start(g)?;
    get(
        g,
        allocate,
        json!({"match_id":fresh["match_id"],"server":"local"}),
        token(&rotated)?,
    )?;
    let server = ticket["server_token"]
        .as_str()
        .context("missing server token")?;
    g.call(allocate, target, Some(server), 401)?;
    g.call(issue, proof, Some(server), 401)?;
    g.call("server.started", fresh, Some(server), 401)?;
    ensure!(
        get(g, "server.started", job.clone(), server)?["started"] == true,
        "server not started"
    );
    let report = json!({"match_id":job["match_id"],"winner_id":ticket["first_id"],"ticks":8,"simulation_ns":400});
    for t in [token(&rotated)?, token(&replacement)?] {
        g.call("server.result", report.clone(), Some(t), 401)?;
    }
    ensure!(
        get(g, "server.result", report, server)?["recorded"] == true,
        "server result missing"
    );
    let launch = start(g)?;
    let server_key = format!("arena_{}", nonce()?);
    let request = json!({"match_id":launch["match_id"],"server":"local","server_token":server_key});
    g.call(
        "admin.assign",
        request.clone(),
        Some(token(&replacement)?),
        403,
    )?;
    ensure!(
        get(g, "admin.assign", request, token(&rotated)?)?["created"] == true,
        "assignment not created"
    );
    let cancel = json!({"match_id":launch["match_id"],"server":"local","action":"cancel"});
    g.call(
        "admin.assignment",
        cancel.clone(),
        Some(token(&replacement)?),
        403,
    )?;
    ensure!(
        get(g, "admin.assignment", cancel, token(&rotated)?)?["state"] == "cancelled",
        "cancellation failed"
    );

    let history = |action: &str| -> Result<Vec<Value>> {
        let page = get(g, LOG, json!({"action":action}), owner)?;
        ensure!(page["next"].is_null(), "unexpected continuation");
        let text = page.to_string();
        for value in [
            owner,
            player["name"].as_str().context("missing name")?,
            subject,
            signed["proof"].as_str().context("missing proof")?,
            active["proof"].as_str().context("missing proof")?,
            ticket["first_ticket"].as_str().context("missing ticket")?,
            &server_key,
            server,
            id,
            dispatcher,
        ] {
            ensure!(
                !text.contains(value),
                "incident export disclosed private data"
            );
        }
        let (pairs, rest) = rows(&page, "events")?.as_chunks::<2>();
        ensure!(rest.is_empty(), "unpaired attempt");
        let mut outcomes = vec![];
        for [end, begin] in pairs {
            ensure!(
                end["action"] == action
                    && begin["outcome"] == "attempt"
                    && end["operation_id"] == begin["operation_id"]
                    && begin["created_at"].as_i64().context("missing time")?
                        <= end["created_at"].as_i64().context("missing time")?,
                "broken attempt pair"
            );
            outcomes.push(end.clone());
        }
        Ok(outcomes)
    };
    let roles = |action: &str| -> Result<Value> {
        Ok(Value::Array(
            history(action)?
                .iter()
                .map(|r| json!([r["role"], r["outcome"]]))
                .collect(),
        ))
    };
    ensure!(
        roles(allocate)?
            == json!([
                ["dispatcher", "ok"],
                ["dispatcher", "conflict"],
                ["dispatcher", "ok"],
                ["identity", "forbidden"]
            ])
            && roles(issue)?
                == json!([
                    ["identity", "ok"],
                    ["identity", "ok"],
                    ["identity", "ok"],
                    ["dispatcher", "forbidden"]
                ]),
        "incorrect service role or outcome"
    );
    let revoked = history("admin.revoke_staff")?
        .into_iter()
        .filter(|r| r["outcome"] == "ok")
        .map(|r| r["target_role"].clone())
        .collect::<Vec<_>>();
    ensure!(
        revoked == ["identity", "dispatcher"],
        "incorrect revocation history"
    );
    Ok(())
}

fn history(
    g: &Game,
    other: &Game,
    owner: &str,
    sql: impl Fn(&str) -> Result<String>,
) -> Result<BTreeSet<String>> {
    let staff = get(g, "admin.grant", json!({"role":"operator"}), owner)?;
    let operator = token(&staff)?;
    other.call(LOG, json!({}), Some(operator), 401)?;
    g.call("admin.statement", json!({}), Some(operator), 403)?;
    let person = g.register()?;
    let target = json!({"id":person["id"]});
    // A failed follow-up write must roll back revocation, and an unavailable
    // journal must prevent the admin operation from proceeding at all.
    for (table, constraint) in [
        ("admin_events", "admin_events_check"),
        ("incidents", "reject_event"),
    ] {
        sql(&format!(
            "ALTER TABLE keldryon.{table} ADD CONSTRAINT {constraint} CHECK (false) NOT VALID"
        ))?;
        g.call("admin.revoke", target.clone(), Some(operator), 400)?;
        ensure!(
            get(g, "auth.me", json!({}), token(&person)?)?["id"] == person["id"],
            "revocation persisted despite failed audit"
        );
        if table == "admin_events" {
            ensure!(
                get(g, LOG, json!({}), operator)?["events"][0]["outcome"] == "invalid_input",
                "missing refusal"
            );
        }
        sql(&format!(
            "ALTER TABLE keldryon.{table} DROP CONSTRAINT {constraint}"
        ))?;
    }
    ensure!(
        get(g, "admin.revoke", target, operator)?["revoked"] == 1,
        "session not revoked"
    );
    for i in 0..26 {
        get(
            g,
            "admin.access",
            json!({"id":person["id"],"disabled":i%2==0}),
            owner,
        )?;
    }
    let drain = |seconds: i32| {
        get(
            g,
            "admin.drain",
            json!({"name":"local","generation":1,"seconds":seconds}),
            owner,
        )
    };
    ensure!(
        !drain(90)?["drain_until"].is_null()
            && get(g, "admin.nodes", json!({}), owner)?["nodes"][0]["free"] == 0
            && drain(0)?["drain_until"].is_null(),
        "node drain mismatch"
    );
    let limit = json!({"enabled":true,"revision":0,"cap_cents":1100});
    let budget = get(g, "admin.limit", limit.clone(), owner)?;
    let id = nonce()?;
    let id = &id[..40];
    get(g, "admin.reserve", reservation(&budget, id), owner)?;
    g.call("admin.limit", limit, Some(owner), 409)?;
    ensure!(
        sql("SELECT count(*) FROM keldryon.admin_events")? == "27"
            && sql("SELECT count(*) FROM keldryon.budget_events")? == "2",
        "wrong admin activity"
    );
    let when = 1_735_689_600_123_i64;
    sql(&format!("UPDATE keldryon.incidents SET created_at={when}"))?;
    let text = sql("SELECT json_agg(i ORDER BY id DESC) FROM keldryon.incidents i")?;
    let expected: Vec<Value> = serde_json::from_str(&text)?;
    let fields = [
        "id",
        "operation_id",
        "role",
        "target_role",
        "action",
        "created_at",
        "outcome",
    ];
    ensure!(
        expected.len() > 100
            && !text.contains(id)
            && expected.iter().all(|e| e.as_object().is_some_and(
                |m| m.len() == fields.len() && fields.iter().all(|k| m.contains_key(*k))
            )),
        "unexpected audit fields or count"
    );
    let mut events = Vec::new();
    let mut query = json!({"from_ms":when,"to_ms":when});
    loop {
        let page = get(g, LOG, query.clone(), operator)?;
        let items = rows(&page, "events")?;
        ensure!(
            page == get(g, LOG, query.clone(), owner)? && (1..=50).contains(&items.len()),
            "different history for owner"
        );
        events.extend_from_slice(items);
        ensure!(events.len() <= expected.len(), "unexpected audit rows");
        if page["next"].is_null() {
            break;
        }
        ensure!(
            page["next"] == events.last().context("empty page")?["id"],
            "bad incident cursor"
        );
        query["after"] = page["next"].clone();
    }
    ensure!(events == expected, "incident ledger diverged");
    for outside in [json!({"from_ms":when+1}), json!({"to_ms":when-1})] {
        ensure!(
            get(g, LOG, outside, operator)?["events"] == json!([]),
            "timestamp filtering failed"
        );
    }
    for (op, count) in [
        ("access", 26),
        ("revoke", 1),
        ("drain", 2),
        ("limit", 1),
        ("reserve", 1),
    ] {
        let action = format!("admin.{op}");
        let successes = events
            .iter()
            .filter(|e| e["action"] == action && e["outcome"] == "ok")
            .collect::<Vec<_>>();
        ensure!(successes.len() == count, "unexpected action count");
        query = json!({"operation_id":successes[0]["operation_id"],"action":action});
        let page = get(g, LOG, query.clone(), operator)?;
        let pair = rows(&page, "events")?;
        ensure!(
            pair.len() == 2
                && pair[0] == *successes[0]
                && pair[1]["operation_id"] == query["operation_id"]
                && pair[1]["outcome"] == "attempt",
            "missing attempt"
        );
    }
    for bad in [
        json!({"project":"other"}),
        json!({"operation_id":"not-a-uuid"}),
        json!({"from_ms":2,"to_ms":1}),
        json!({"after":-1}),
        json!({"to_ms":1u64<<53}),
        json!({"action":"admin.me"}),
    ] {
        g.call(LOG, bad, Some(operator), 400)?;
    }
    for field in ["action", "operation_id", "after", "from_ms", "to_ms"] {
        g.call(LOG, json!({(field):null}), Some(operator), 400)?;
    }
    ensure!(
        get(g, "admin.revoke_staff", json!({"id":staff["id"]}), owner)?["changed"] == true,
        "operator not revoked"
    );
    g.call(LOG, query, Some(operator), 401)?;
    g.call(LOG, json!({"after":events[49]["id"]}), Some(operator), 401)?;
    events
        .iter()
        .map(|e| {
            e["operation_id"]
                .as_str()
                .map(String::from)
                .context("missing operation ID")
        })
        .collect()
}

pub fn incidents(root: &Path, args: &[String]) -> Result<()> {
    ensure!(args.is_empty(), "Usage: cargo xtask incidents");
    let cluster = Cluster::new()?;
    let projects = Projects::provision(root, &cluster)?;
    let mut left = projects.game("first", ROLE)?;
    let mut right = projects.game("second", "second_game")?;
    for env in [&mut left, &mut right] {
        for (k, v) in [("NAME", "local"), ("REGION", "test"), ("SLOTS", "8")] {
            env.insert(format!("KELDRYON_NODE_{k}"), v.into());
        }
    }
    let binary = game::binary(root);
    let a = Game::start(&binary, &left)?;
    let b = Game::start(&binary, &right)?;
    let mut ids = BTreeSet::new();
    for (g, other, config, name, role) in [
        (&a, &b, left, "first", ROLE),
        (&b, &a, right, "second", "second_game"),
    ] {
        let key = &config["KELDRYON_ADMIN_TOKEN"];
        services(g, other, key)?;
        let local = history(g, other, key, |stmt| projects.sql(name, role, stmt))?;
        ensure!(ids.is_disjoint(&local), "cross-project incident IDs");
        ids.extend(local);
    }
    a.stop()?;
    b.stop()?;
    drop(projects);
    cluster.close()?;
    println!("Two games, service grants, rotation, revocation and server isolation OK");
    println!(
        "Atomic refusal, access, node and budget history, equal timestamps and scoped export OK"
    );
    Ok(())
}
