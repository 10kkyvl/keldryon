use super::*;

pub(super) fn run(s: &Suite, g: &Game) -> Result<()> {
    let key = &s.admin;
    let admin = |op: &str, body| rpc(g, &format!("admin.{op}"), body, key);
    let a = g.register()?;
    let id = json!({"id":a["id"]});
    let disabled = add(&id, json!({"disabled":true}));
    for other in [None, Some(token(&a)?), a["secret"].as_str()] {
        g.call("admin.access", disabled.clone(), other, 401)?;
    }
    deny(g, "auth.me", json!({}), key, 401)?;
    deny(g, "admin.players", json!({"prefix":"%"}), key, 400)?;
    deny(
        g,
        "admin.revoke",
        json!({"id":9007199254740991u64}),
        key,
        404,
    )?;
    for bad in [0, -1, 1i64 << 53] {
        deny(g, "admin.sessions", json!({"id":bad}), key, 400)?;
        deny(
            g,
            "admin.access",
            json!({"id":bad,"disabled":true}),
            key,
            400,
        )?;
    }
    ensure!(admin("players", json!({"prefix":a["name"]}))?["players"][0]["disabled"] == false);
    s.sql(
        "INSERT INTO keldryon.accounts(name) SELECT 'synthetic_' || n FROM generate_series(1,26) n",
    )?;
    let page = admin("players", json!({"prefix":"synthetic_"}))?;
    ensure!(array(&page["players"])?.len() == 25 && page["next"] == page["players"][24]["id"]);
    let end = admin(
        "players",
        json!({"prefix":"synthetic_","after":page["next"]}),
    )?;
    ensure!(
        array(&end["players"])?.len() == 1
            && end["next"].is_null()
            && num(&end["players"][0]["id"])? > num(&page["next"])?
    );
    let before = admin("overview", json!({}))?;
    ensure!(num(&before["accounts"])? >= 27 && num(&before["sessions"])? > 0);
    let other = login(g, &a)?;
    ensure!(array(&admin("sessions", id.clone())?["sessions"])?.len() == 2);
    ensure!(admin("revoke", id.clone())? == json!({"revoked":2}));
    for stale in [&a, &other] {
        deny(g, "auth.me", json!({}), token(stale)?, 401)?;
    }
    let fresh = login(g, &a)?;
    let mut revoked =
        race::<2>(|_| admin("access", disabled.clone()))?.map(|v| v["revoked"].as_u64());
    revoked.sort();
    ensure!(revoked == [Some(0), Some(1)]);
    g.call(
        "auth.login",
        json!({"name":a["name"],"secret":a["secret"]}),
        None,
        401,
    )?;
    ensure!(admin("overview", json!({}))?["disabled"] == num(&before["disabled"])? + 1);
    ensure!(admin("sessions", id.clone())? == json!({"sessions":[]}));
    ensure!(
        admin("access", add(&id, json!({"disabled":false})))?
            == json!({"disabled":false,"revoked":0})
    );
    deny(g, "auth.me", json!({}), token(&fresh)?, 401)?;
    ensure!(login(g, &a)?["id"] == a["id"]);
    let audit = admin("audit", json!({}))?;
    for (i, (action, count)) in [("enable", 0), ("disable", 1), ("revoke", 2)]
        .into_iter()
        .enumerate()
    {
        let event = &audit["events"][i];
        ensure!(
            event["action"] == action
                && event["revoked"] == count
                && event["account_id"] == a["id"]
        );
    }
    ensure!(admin("me", json!({}))? == json!({"role":"owner","id":null}));
    deny(g, "admin.grant", json!({"role":"owner"}), key, 400)?;
    let support = admin("grant", json!({"role":"support"}))?;
    let operator = admin("grant", json!({"role":"operator"}))?;
    let staff = admin("staff", json!({}))?;
    let staff = array(&staff["staff"])?;
    ensure!(
        staff.len() >= 2 && staff[0]["id"] == operator["id"] && staff[1]["id"] == support["id"]
    );
    ensure!(
        s.sql("SELECT count(*) FROM keldryon.staff WHERE octet_length(token_hash)=32")?
            == staff.len().to_string()
    );
    let player = g.register()?;
    let target = json!({"id":player["id"]});
    let budget = admin("budget", json!({}))?;
    let policy = json!({"revision":budget["revision"],"enabled":budget["enabled"]!=true,"cap_cents":budget["cap_cents"]});
    let history = || s.sql("SELECT to_jsonb(e) FROM keldryon.budget_events e ORDER BY id");
    let initial = history()?;
    for grant in [&operator, &support] {
        let t = token(grant)?;
        ensure!(
            rpc(g, "admin.me", json!({}), t)? == json!({"id":grant["id"],"role":grant["role"]})
        );
        ensure!(rpc(g, "admin.sessions", target.clone(), t)? == admin("sessions", target.clone())?);
        ensure!(rpc(g, "admin.budget", json!({}), t)? == budget);
        deny(g, "auth.me", json!({}), t, 401)?;
        for (action, body) in [
            ("access", add(&target, json!({"disabled":true}))),
            ("grant", json!({"role":"owner"})),
            ("revoke_staff", json!({"id":grant["id"]})),
            ("staff", json!({})),
            ("limit", policy.clone()),
            ("reserve", json!({})),
            ("statement", json!({})),
        ] {
            ensure!(
                deny(g, &format!("admin.{action}"), body, t, 403)? == json!({"error":"forbidden"})
            );
        }
    }
    deny(g, "admin.revoke", target.clone(), token(&support)?, 403)?;
    ensure!(rpc(g, "auth.me", json!({}), token(&player)?)?["id"] == player["id"]);
    ensure!(admin("budget", json!({}))? == budget && history()? == initial);
    ensure!(rpc(g, "admin.revoke", target.clone(), token(&operator)?)? == json!({"revoked":1}));
    deny(g, "auth.me", json!({}), token(&player)?, 401)?;
    deny(g, "admin.incidents", json!({}), token(&support)?, 403)?;
    let query = json!({"action":"admin.revoke"});
    let page = rpc(g, "admin.incidents", query.clone(), token(&operator)?)?;
    ensure!(admin("incidents", query)? == page);
    let result = &page["events"][0];
    let attempt = &page["events"][1];
    ensure!(
        result["role"] == "operator"
            && result["outcome"] == "ok"
            && attempt["outcome"] == "attempt"
            && result["operation_id"] == attempt["operation_id"]
    );
    for grant in [&operator, &support] {
        for changed in [true, false] {
            ensure!(admin("revoke_staff", json!({"id":grant["id"]}))?["changed"] == changed);
        }
        deny(g, "admin.overview", json!({}), token(grant)?, 401)?;
        deny(g, "admin.revoke", target.clone(), token(grant)?, 401)?;
        if grant == &operator {
            rpc(g, "admin.overview", json!({}), token(&support)?)?;
        }
    }
    ensure!(array(&admin("staff", json!({}))?["staff"])? == &staff[2..]);
    Ok(())
}
