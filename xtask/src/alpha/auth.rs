//! Ownership, concurrent account changes and provider proofs in the disposable project.
use super::*;
use sha2::{Digest, Sha256};

const EXTERNAL: &str = "auth.login_external";
const MINT: &str = "admin.identity_proof";
const BEGIN: &str = "auth.rotate_begin";
const CONFIRM: &str = "auth.rotate_confirm";

fn opaque(value: &Value) -> bool {
    value.as_str().is_some_and(|v| {
        v.len() == 64
            && v.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    })
}
fn sessions(g: &Game, t: &str) -> Result<Vec<Value>> {
    Ok(array(&rpc(g, "auth.sessions", json!({}), t)?["sessions"])?.to_vec())
}
fn links(g: &Game, p: &Value) -> Result<Value> {
    Ok(rpc(g, "auth.identities", json!({}), token(p)?)?["links"].clone())
}
fn secret(p: &Value) -> Value {
    json!({"secret":p["secret"]})
}
fn credentials(p: &Value) -> Value {
    json!({"name":p["name"],"secret":p["secret"]})
}
fn winner(rows: &[Value; 2], field: &str, error: &str) -> Result<usize> {
    let index = rows
        .iter()
        .position(|v| v.get(field).is_some())
        .context("Missing successful outcome")?;
    ensure!(
        rows[1 - index] == json!({"error":error}),
        "Expected exactly one rejected concurrent request"
    );
    Ok(index)
}

fn ownership(g: &Game) -> Result<()> {
    for name in [
        "",
        "ab",
        "Aaa",
        "0aa",
        "_aa",
        "a-b",
        &"a".repeat(33),
        "aaé",
        "abc\n",
    ] {
        ensure!(
            g.call("auth.register", json!({"name":name}), None, 400)?
                == json!({"error":"invalid_input"})
        );
    }
    g.call(
        "auth.register",
        json!({"name":"abc","secret":"client"}),
        None,
        400,
    )?;
    let [owner, other] = players(g)?;
    let bearer = token(&owner)?;
    let identity = json!({"id":owner["id"],"name":owner["name"]});
    ensure!(owner == add(&identity, json!({"secret":owner["secret"],"token":bearer})));
    ensure!(
        owner["token"] != owner["secret"] && opaque(&owner["token"]) && opaque(&owner["secret"])
    );
    ensure!(rpc(g, "auth.me", json!({}), bearer)? == identity);
    g.call("auth.register", json!({"name":owner["name"]}), None, 409)?;
    deny(g, "auth.me", json!({"id":other["id"]}), bearer, 400)?;
    for invalid in [None, owner["secret"].as_str(), Some(&"0".repeat(64))] {
        ensure!(g.call("auth.me", json!({}), invalid, 401)? == json!({"error":"unauthorized"}));
    }
    for wrong in [&owner["token"], &other["secret"]] {
        g.call(
            "auth.login",
            json!({"name":owner["name"],"secret":wrong}),
            None,
            401,
        )?;
        deny(g, "auth.rotate", json!({"secret":wrong}), bearer, 401)?;
    }
    let sign_in = |account: &Value| -> Result<Value> {
        let result = login(g, account)?;
        ensure!(result == add(&identity, json!({"token":token(&result)?})));
        Ok(result)
    };
    let second = sign_in(&owner)?;
    let rows = sessions(g, bearer)?;
    ensure!(rows.len() == 2 && rows[0]["current"] == false && rows[1]["current"] == true);
    for row in &rows {
        ensure!(
            row.as_object()
                .is_some_and(|o| o.len() == 4 && o.contains_key("id"))
        );
        ensure!(num(&row["expires_at"])?.checked_sub(num(&row["created_at"])?) == Some(3600));
    }
    let target = json!({"id":rows[0]["id"]});
    for id in [0, -1, 1i64 << 53] {
        deny(g, "auth.revoke", json!({"id":id}), bearer, 400)?;
    }
    ensure!(rpc(g, "auth.revoke", target.clone(), token(&other)?)? == json!({"revoked":false}));
    ensure!(rpc(g, "auth.me", json!({}), token(&second)?)? == identity);
    let results = race::<2>(|_| rpc(g, "auth.revoke", target.clone(), bearer))?;
    for revoked in [false, true] {
        ensure!(results.contains(&json!({"revoked":revoked})));
    }
    deny(g, "auth.me", json!({}), token(&second)?, 401)?;
    let first = sign_in(&owner)?;
    for _ in 0..5 {
        sign_in(&owner)?;
    }
    // Seven active sessions. Two simultaneous logins must evict exactly one.
    let newest = race::<2>(|_| sign_in(&owner))?;
    deny(g, "auth.me", json!({}), bearer, 401)?;
    ensure!(rpc(g, "auth.me", json!({}), token(&first)?)? == identity);
    ensure!(sessions(g, token(&first)?)?.len() == 8);
    for device in &newest {
        ensure!(rpc(g, "auth.me", json!({}), token(device)?)? == identity);
    }
    let rotated = rpc(g, "auth.rotate", secret(&owner), token(&first)?)?;
    ensure!(rotated["secret"] != owner["secret"]);
    let current = token(&rotated)?;
    ensure!(rpc(g, "auth.me", json!({}), current)? == identity && sessions(g, current)?.len() == 1);
    for device in [&first, &newest[0], &newest[1]] {
        deny(g, "auth.me", json!({}), token(device)?, 401)?;
    }
    g.call("auth.login", credentials(&owner), None, 401)?;
    ensure!(rpc(g, "auth.logout", json!({}), current)? == json!({"revoked":true}));
    deny(g, "auth.logout", json!({}), current, 401)?;
    let fresh = sign_in(&add(&owner, secret(&rotated)))?;
    ensure!(rpc(g, "auth.me", json!({}), token(&fresh)?)? == identity);
    ensure!(sessions(g, token(&other)?)?.len() == 1);
    Ok(())
}

fn identity(s: &Suite, g: &Game) -> Result<()> {
    let accounts = players::<2>(g)?;
    let subject = random(32)?;
    // Only the local test fixture issues these test-provider proofs.
    let grant = |target: Option<&Value>, identity: &str, expired: bool| -> Result<Value> {
        let proof = random(32)?;
        let digest = format!("{:x}", Sha256::digest(proof.as_bytes()));
        let age = if expired { 90 } else { 0 };
        let id = match target {
            Some(p) => num(&p["id"])?.to_string(),
            None => "NULL".into(),
        };
        s.sql(&format!(
            "INSERT INTO keldryon.test_identity_proofs
            (proof_hash, subject_hash, target_id, issued_at, expires_at)
            VALUES (decode('{digest}', 'hex'), decode('{identity}', 'hex'),
            {id}, statement_timestamp() - interval '{age} seconds',
            statement_timestamp() + interval '{} seconds')",
            60 - age
        ))?;
        Ok(json!({"provider":"test","proof":proof}))
    };
    let proof = || grant(None, &subject, false);
    let request =
        |p: &Value| -> Result<Value> { Ok(add(&grant(Some(p), &subject, false)?, secret(p))) };
    let denied = json!({"error":"unauthorized"});
    for body in [
        json!({"provider":"test","proof":subject}),
        json!({"provider":"unknown","proof":subject}),
        grant(None, &subject, true)?,
        proof()?,
    ] {
        ensure!(g.call(EXTERNAL, body, None, 401)? == denied);
    }
    g.call(
        EXTERNAL,
        add(&proof()?, json!({"name":accounts[0]["name"]})),
        None,
        400,
    )?;
    let grants = [request(&accounts[0])?, request(&accounts[1])?];
    g.call("auth.link", grants[0].clone(), None, 401)?;
    for p in &accounts {
        deny(
            g,
            "auth.link",
            add(&grants[0], secret(&accounts[1])),
            token(p)?,
            401,
        )?;
        ensure!(links(g, p)? == json!([]));
    }
    for (i, p) in accounts.iter().enumerate() {
        let id = num(&p["id"])?;
        rpc(
            g,
            "profile.put",
            json!({"owner_id":id,"version":0,"data":{"slot":i}}),
            token(p)?,
        )?;
        ensure!(
            s.sql(&format!(
                "SELECT keldryon.award_match({id}, {})",
                7_000_000_000_000_000u64 + i as u64
            ))? == "t"
        );
    }
    let claims = race(|i| {
        g.call_any(
            "auth.link",
            grants[i].clone(),
            Some(token(&accounts[i])?),
            &[200, 409],
        )
    })?;
    let index = winner(&claims, "id", "conflict")?;
    let (owner, other, link) = (&accounts[index], &accounts[1 - index], &claims[index]);
    let t = token(owner)?;
    ensure!(links(g, owner)? == json!([link]) && links(g, other)? == json!([]));
    ensure!(s.sql(&format!("SELECT count(*) FROM keldryon.identity_links WHERE subject_hash = decode('{subject}', 'hex')"))?=="1");
    ensure!(deny(g, "auth.link", grants[index].clone(), t, 401)? == denied);
    ensure!(g.call(EXTERNAL, grant(Some(owner), &subject, false)?, None, 401)? == denied);
    ensure!(deny(g, "auth.link", add(&proof()?, secret(owner)), t, 401)? == denied);
    let pass = proof()?;
    let session = g.call(EXTERNAL, pass.clone(), None, 200)?;
    ensure!(session["id"] == owner["id"] && session["name"] == owner["name"]);
    ensure!(g.call(EXTERNAL, pass.clone(), None, 401)? == denied);
    let external = token(&session)?;
    for (op, body) in [
        ("profile.get", json!({"owner_id":owner["id"]})),
        ("wallet.history", json!({})),
    ] {
        ensure!(rpc(g, op, body.clone(), external)? == rpc(g, op, body, t)?);
    }
    ensure!(rpc(g, "wallet.get", json!({}), external)? == json!({"coins":10}));
    let unlink = add(&secret(owner), json!({"id":link["id"]}));
    deny(g, "auth.unlink", add(&unlink, secret(other)), t, 401)?;
    ensure!(
        rpc(g, "auth.unlink", add(&unlink, secret(other)), token(other)?)?
            == json!({"unlinked":false})
    );
    ensure!(links(g, owner)? == json!([link]));
    let second = rpc(
        g,
        "auth.link",
        add(&grant(Some(owner), &random(32)?, false)?, secret(owner)),
        t,
    )?;
    ensure!(links(g, owner)? == json!([link, second]));

    s.sql("ALTER TABLE keldryon.test_identity_proofs RENAME TO offline_proofs")?;
    let offline = (|| -> Result<()> {
        ensure!(g.call(EXTERNAL, pass, None, 503)? == json!({"error":"unavailable"}));
        ensure!(login(g, owner)?["id"] == owner["id"]);
        Ok(())
    })();
    s.sql("ALTER TABLE keldryon.offline_proofs RENAME TO test_identity_proofs")?;
    offline?;
    let outstanding = proof()?;
    for unlinked in [true, false] {
        ensure!(rpc(g, "auth.unlink", unlink.clone(), t)? == json!({"unlinked":unlinked}));
    }
    deny(g, "auth.me", json!({}), external, 401)?;
    ensure!(links(g, owner)? == json!([second]));
    ensure!(g.call(EXTERNAL, proof()?, None, 401)? == denied);
    rpc(
        g,
        "auth.unlink",
        add(&unlink, json!({"id":second["id"]})),
        t,
    )?;
    ensure!(links(g, owner)? == json!([]));
    deny(g, "auth.unlink", add(&unlink, json!({"id":0})), t, 400)?;
    ensure!(login(g, owner)?["id"] == owner["id"]);
    // A pre-unlink login proof must not authenticate the next owner.
    rpc(g, "auth.link", request(other)?, token(other)?)?;
    ensure!(g.call(EXTERNAL, outstanding, None, 401)? == denied);
    ensure!(g.call(EXTERNAL, proof()?, None, 200)?["id"] == other["id"]);
    Ok(())
}

fn rotation(s: &Suite, g: &Game) -> Result<(Value, Value)> {
    let [owner, peer] = players(g)?;
    let account = num(&owner["id"])?;
    let t = token(&owner)?;
    let old = secret(&owner);
    let active = format!("FROM keldryon.secret_rotations WHERE account_id = {account}");
    let count = || s.sql(&format!("SELECT count(*) {active}"));
    g.call(BEGIN, old.clone(), None, 401)?;
    deny(g, BEGIN, secret(&peer), t, 401)?;
    deny(g, BEGIN, add(&old, json!({"id":account})), t, 400)?;
    ensure!(count()? == "0");

    // A begin with a lost response leaves the previous login valid.
    let issued = rpc(g, BEGIN, old.clone(), t)?;
    ensure!(issued["id"] == account && issued["name"] == owner["name"]);
    ensure!(opaque(&issued["secret"]) && issued["secret"] != old["secret"]);
    let expiry = num(&issued["expires_at"])?;
    ensure!(s.sql(&format!("SELECT floor(extract(epoch FROM expires_at))::bigint = {expiry}
        AND expires_at BETWEEN now() + interval '4 minutes' AND now() + interval '5 minutes' {active}"))?=="t");
    let other = login(g, &owner)?;
    let devices = [t, token(&other)?];
    for op in [BEGIN, "auth.rotate"] {
        deny(g, op, old.clone(), devices[1], 409)?;
    }
    let pending = secret(&issued);
    g.call(
        "auth.login",
        add(&credentials(&owner), pending.clone()),
        None,
        401,
    )?;
    for bearer in [devices[1], token(&peer)?] {
        deny(g, CONFIRM, pending.clone(), bearer, 401)?;
    }
    deny(g, CONFIRM, old.clone(), t, 401)?;
    s.sql(&format!(
        "UPDATE keldryon.secret_rotations SET expires_at=now() WHERE account_id={account}"
    ))?;
    deny(g, CONFIRM, pending.clone(), t, 401)?;

    let third = login(g, &owner)?;
    let abandoned = rpc(g, BEGIN, old.clone(), token(&third)?)?;
    rpc(g, "auth.logout", json!({}), token(&third)?)?;
    ensure!(count()? == "0");
    deny(g, CONFIRM, secret(&abandoned), token(&third)?, 401)?;

    let results = race(|i| g.call_any(BEGIN, old.clone(), Some(devices[i]), &[200, 409]))?;
    let index = winner(&results, "secret", "conflict")?;
    let proposal = secret(&results[index]);
    ensure!(count()? == "1");
    deny(g, CONFIRM, pending, t, 401)?;
    deny(g, CONFIRM, proposal.clone(), devices[1 - index], 401)?;
    let accepted =
        race(|_| g.call_any(CONFIRM, proposal.clone(), Some(devices[index]), &[200, 401]))?;
    winner(&accepted, "token", "unauthorized")?;
    ensure!(count()? == "0");
    ensure!(
        s.sql(&format!(
            "SELECT count(*) FROM keldryon.sessions WHERE account_id={account}"
        ))? == "1"
    );
    for device in devices {
        deny(g, "auth.me", json!({}), device, 401)?;
    }
    g.call("auth.login", credentials(&owner), None, 401)?;
    // Ignore the returned token. A fresh login must recover this same account.
    let recovered = login(g, &add(&owner, proposal.clone()))?;
    ensure!(recovered["id"] == account);
    deny(g, CONFIRM, proposal.clone(), token(&recovered)?, 401)?;
    ensure!(sessions(g, token(&recovered)?)?.len() == 2);
    ensure!(rpc(g, "auth.me", json!({}), token(&peer)?)?["id"] == peer["id"]);
    Ok((owner, proposal))
}

struct Studio {
    sign_in: Value,
    consumed: Value,
    revoked: Value,
    active: Value,
}
fn studio(s: &Suite, g: &Game) -> Result<Studio> {
    let key = &s.admin;
    let [left, right] = players(g)?;
    let subject = random(32)?;
    let id = num(&left["id"])?;
    let count = || {
        s.sql(&format!(
            "SELECT count(*) FROM keldryon.studio_identity_proofs WHERE account_id={id}"
        ))
    };
    let target = json!({"purpose":"link","subject":subject,"target_id":id});
    let sign_in = json!({"purpose":"login","subject":subject,"target_id":null});
    let issue = |request: &Value| -> Result<Value> {
        let value = rpc(g, MINT, request.clone(), key)?;
        ensure!(value["provider"] == "studio" && opaque(&value["proof"]) && value["proof"] != *key);
        let expiry = num(&value["expires_at"])?;
        ensure!(s.sql(&format!("SELECT to_timestamp({expiry}) BETWEEN now() + interval '50 seconds' AND now() + interval '1 minute'"))?=="t");
        Ok(json!({"provider":"studio","proof":value["proof"]}))
    };
    let bind = |p: &Value, pass: &Value, statuses: &[u16]| {
        g.call_any("auth.link", add(pass, secret(p)), Some(token(p)?), statuses)
    };
    let l = token(&left)?;
    for bearer in [None, Some(l)] {
        g.call(MINT, target.clone(), bearer, 401)?;
    }
    for role in ["operator", "support"] {
        let staff = rpc(g, "admin.grant", json!({"role":role}), key)?;
        deny(g, MINT, target.clone(), token(&staff)?, 403)?;
        rpc(g, "admin.revoke_staff", json!({"id":staff["id"]}), key)?;
    }
    for invalid in [
        json!({"subject":""}),
        json!({"subject":"x".repeat(129)}),
        json!({"subject":"a b"}),
        json!({"purpose":{"link":null}}),
        json!({"purpose":"login"}),
        json!({"target_id":1u64<<53}),
        json!({"target_id":null}),
    ] {
        deny(g, MINT, add(&target, invalid), key, 400)?;
    }
    deny(
        g,
        MINT,
        json!({"subject":subject,"purpose":"login"}),
        key,
        400,
    )?;
    deny(g, MINT, sign_in.clone(), key, 404)?;
    ensure!(count()? == "0");

    let proof = issue(&target)?;
    bind(&right, &proof, &[401])?;
    bind(&left, &add(&proof, json!({"provider":"test"})), &[401])?;
    g.call(EXTERNAL, proof.clone(), None, 401)?;
    deny(g, "auth.link", add(&proof, secret(&right)), l, 401)?;
    deny(
        g,
        "auth.link",
        add(&proof, json!({"secret":left["secret"],"subject":subject})),
        l,
        400,
    )?;
    let link = bind(&left, &proof, &[200])?;
    bind(&left, &proof, &[401])?;
    ensure!(links(g, &left)? == json!([link]));
    deny(
        g,
        MINT,
        add(&sign_in, json!({"subject":random(32)?})),
        key,
        404,
    )?;
    let expired = issue(&sign_in)?;
    s.sql(&format!("UPDATE keldryon.studio_identity_proofs SET issued_at=now()-interval '1 minute', expires_at=now() WHERE account_id={id}"))?;
    g.call(EXTERNAL, expired, None, 401)?;
    let consumed = issue(&sign_in)?;
    bind(&left, &consumed, &[401])?;
    g.call(
        EXTERNAL,
        add(&consumed, json!({"subject":subject})),
        None,
        400,
    )?;
    let results = race(|_| g.call_any(EXTERNAL, consumed.clone(), None, &[200, 401]))?;
    let session = &results[winner(&results, "token", "unauthorized")?];
    ensure!(session["id"] == id && sessions(g, l)?.len() == 2);
    g.call(EXTERNAL, consumed.clone(), None, 401)?;
    let revoked = issue(&sign_in)?;
    ensure!(
        rpc(
            g,
            "auth.unlink",
            json!({"id":link["id"],"secret":left["secret"]}),
            l
        )?["unlinked"]
            == true
    );
    deny(g, "auth.me", json!({}), token(session)?, 401)?;
    ensure!(count()? == "0");
    bind(
        &right,
        &issue(&add(&target, json!({"target_id":right["id"]})))?,
        &[200],
    )?;
    g.call(EXTERNAL, revoked.clone(), None, 401)?;
    ensure!(g.call(EXTERNAL, issue(&sign_in)?, None, 200)?["id"] == right["id"]);
    ensure!(rpc(g, "auth.me", json!({}), l)?["id"] == id);

    let alias = random(32)?;
    let players = [&left, &right];
    let claim = |p: &Value| issue(&add(&target, json!({"subject":alias,"target_id":p["id"]})));
    let proofs = [claim(&left)?, claim(&right)?];
    let claims = race(|i| bind(players[i], &proofs[i], &[200, 409]))?;
    let index = winner(&claims, "id", "conflict")?;
    let grant = issue(&add(&sign_in, json!({"subject":alias})))?;
    ensure!(g.call(EXTERNAL, grant, None, 200)?["id"] == players[index]["id"]);
    ensure!(s.sql(&format!("SELECT count(*) FROM keldryon.identity_links WHERE provider='studio' AND account_id IN ({id}, {})",num(&right["id"])?))?=="2");

    for _ in count()?.parse::<u64>()?..32 {
        rpc(g, MINT, target.clone(), key)?;
    }
    deny(g, MINT, target.clone(), key, 409)?;
    ensure!(count()? == "32");
    rpc(g, "admin.access", json!({"id":id,"disabled":true}), key)?;
    deny(g, MINT, target, key, 404)?;
    rpc(g, "admin.access", json!({"id":id,"disabled":false}), key)?;
    Ok(Studio {
        sign_in,
        consumed,
        revoked,
        active: right,
    })
}

pub(super) struct Accounts {
    committed: (Value, Value),
    studio: Studio,
    owner: Value,
    pending: Value,
}
pub(super) fn run(s: &Suite, g: &Game) -> Result<Accounts> {
    ownership(g)?;
    identity(s, g)?;
    // Keep the rotation and provider checks on a fresh service instance.
    let other = s.start()?;
    let committed = rotation(s, &other)?;
    let studio = studio(s, &other)?;
    let owner = other.register()?;
    let pending = rpc(&other, BEGIN, secret(&owner), token(&owner)?)?;
    other.stop()?;
    Ok(Accounts {
        committed,
        studio,
        owner,
        pending,
    })
}

pub(super) fn after(s: &Suite, g: &Game, accounts: Accounts) -> Result<()> {
    let Accounts {
        committed: (previous, updated),
        studio,
        owner,
        pending,
    } = accounts;
    deny(g, "auth.me", json!({}), token(&previous)?, 401)?;
    deny(g, CONFIRM, updated.clone(), token(&previous)?, 401)?;
    g.call("auth.login", credentials(&previous), None, 401)?;
    ensure!(login(g, &add(&previous, updated))?["id"] == previous["id"]);

    let candidate = secret(&pending);
    let changed = add(&owner, candidate.clone());
    let session = login(g, &owner)?;
    g.call("auth.login", credentials(&changed), None, 401)?;
    rpc(g, CONFIRM, candidate.clone(), token(&owner)?)?;
    deny(g, "auth.me", json!({}), token(&session)?, 401)?;
    deny(g, CONFIRM, candidate, token(&owner)?, 401)?;
    g.call("auth.login", credentials(&owner), None, 401)?;
    ensure!(login(g, &changed)?["id"] == owner["id"]);
    ensure!(
        s.sql(&format!(
            "SELECT count(*) FROM keldryon.secret_rotations WHERE account_id={}",
            num(&owner["id"])?
        ))? == "0"
    );

    ensure!(deny(g, MINT, studio.sign_in, &s.admin, 403)? == json!({"error":"admin_disabled"}));
    for proof in [studio.consumed, studio.revoked] {
        g.call(EXTERNAL, proof, None, 401)?;
    }
    ensure!(
        array(&links(g, &studio.active)?)?
            .iter()
            .any(|link| link["provider"] == "studio")
    );
    Ok(())
}
