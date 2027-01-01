//! Two private databases, three game processes and concurrent orders at each cap.
use super::recovery::token;
use super::*;
use crate::game::Game;
use serde_json::{Value, json};
use std::io::Write;
use std::thread;
use std::time::{Duration, Instant};

pub(super) const B: &str = "second_game";

pub(crate) fn nonce() -> Result<String> {
    let mut random = [0; 32];
    getrandom::fill(&mut random).map_err(|_| anyhow!("randomness unavailable"))?;
    Ok(random.iter().map(|b| format!("{b:02x}")).collect())
}

pub(crate) struct Projects<'a> {
    cluster: &'a Cluster,
    credentials: NamedTempFile,
    first: String,
    second: String,
}

impl<'a> Projects<'a> {
    fn clients(&self) -> Clients<'_> {
        Clients::Secured(self.cluster, self.credentials.path())
    }

    pub(crate) fn game(&self, name: &str, role: &str) -> Result<Env> {
        let mut env = game_env(self.cluster, name);
        let password = if role == ROLE {
            &self.first
        } else {
            &self.second
        };
        env.insert(
            "KELDRYON_DATABASE_URL".into(),
            format!("{} password={password}", self.cluster.url(name, role)),
        );
        env.insert("KELDRYON_ADMIN_TOKEN".into(), nonce()?);
        Ok(env)
    }

    pub(crate) fn sql(&self, name: &str, role: &str, query: &str) -> Result<String> {
        let clients = self.clients();
        let bytes = clients.run(
            clients.cmd("psql").args([
                "-XqAtw",
                "-U",
                role,
                "-d",
                database(name)?,
                "-v",
                "ON_ERROR_STOP=1",
                "-c",
                query,
            ]),
            "project SQL failed",
        )?;
        Ok(String::from_utf8(bytes)?.trim().to_owned())
    }

    fn admin(&self, query: &str) -> Result<String> {
        self.sql("postgres", "bootstrap", query)
    }

    fn isolate(&self, db: &str, owner: &str, other: &str) -> Result<()> {
        self.admin(&format!("REVOKE CONNECT ON DATABASE {db} FROM PUBLIC"))?;
        ensure!(
            self.sql(db, owner, "SELECT current_user")? == owner
                && self.admin(&format!(
                    "SELECT has_database_privilege('{other}', '{db}', 'CONNECT')"
                ))? == "f",
            "database isolation failed"
        );
        let foreign = if other == ROLE {
            &self.first
        } else {
            &self.second
        };
        for (role, reason) in [
            (owner, "password authentication failed"),
            (other, "permission denied for database"),
        ] {
            let result = output(
                self.cluster
                    .command("psql")
                    .env("PGPASSWORD", foreign)
                    .args(["-Xqw", "-U", role, "-d", db, "-c", "SELECT 1"]),
                10,
            )?;
            ensure!(
                result.status.code() == Some(2)
                    && String::from_utf8_lossy(&result.stderr).contains(reason),
                "unexpected database access"
            );
        }
        Ok(())
    }

    pub(crate) fn provision(root: &Path, cluster: &'a Cluster) -> Result<Self> {
        ensure!(
            cluster
                .sql("postgres", "SHOW server_version_num")?
                .parse::<u32>()?
                / 10000
                == 16,
            "Use PostgreSQL 16 for this drill"
        );
        let mut credentials = NamedTempFile::new_in(cluster.path())?;
        let mut commands = tempfile::tempfile_in(cluster.path())?;
        let (first, second) = (nonce()?, nonce()?);
        for (role, password, action) in [
            ("bootstrap", &nonce()?, "ALTER"),
            (ROLE, &first, "CREATE"),
            (B, &second, "CREATE"),
        ] {
            writeln!(credentials, "*:*:*:{role}:{password}")?;
            writeln!(
                commands,
                "{action} ROLE {role} LOGIN PASSWORD '{password}';"
            )?;
        }
        commands.rewind()?;
        let setup = output(
            cluster
                .command("psql")
                .args(["-Xqw", "-v", "ON_ERROR_STOP=1", "-d", "postgres"])
                .stdin(commands),
            20,
        )?;
        ensure!(setup.status.success(), "test role creation failed");
        fs::write(
            cluster.path().join("data/pg_hba.conf"),
            "local all all scram-sha-256\n",
        )?;
        ensure!(
            cluster.sql("postgres", "SELECT pg_reload_conf()")? == "t",
            "failed to reload cluster"
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        while cluster.sql("postgres", "SELECT 1").is_ok() {
            ensure!(
                Instant::now() < deadline,
                "password authentication inactive"
            );
        }
        let projects = Self {
            cluster,
            credentials,
            first,
            second,
        };
        projects.admin("REVOKE CONNECT ON DATABASE postgres, template1 FROM PUBLIC")?;
        for (name, owner, other) in [("first", ROLE, B), ("second", B, ROLE)] {
            projects.admin(&format!("CREATE DATABASE {name} OWNER {owner}"))?;
            projects.isolate(name, owner, other)?;
            game::migrate(&game::binary(root), &projects.game(name, owner)?)?;
        }
        Ok(projects)
    }
}

fn statement(g: &Game, key: &str, expected: usize) -> Result<Vec<Value>> {
    let mut events = vec![];
    let mut after = 0;
    loop {
        let body = if after == 0 {
            json!({})
        } else {
            json!({"after":after})
        };
        let page = g.call("admin.statement", body, Some(key), 200)?;
        let rows = page["events"].as_array().context("missing statement")?;
        ensure!(
            (1..=50).contains(&rows.len()) && events.len() + rows.len() <= expected,
            "statement page length"
        );
        for event in rows {
            let id = event["id"].as_u64().context("missing event")?;
            ensure!(
                id > after
                    && event["reserved_cents"].as_u64().context("missing cost")?
                        <= event["cap_cents"].as_u64().context("missing cap")?,
                "event order or balance mismatch"
            );
            events.push(event.clone());
            after = id;
        }
        if page["next"].is_null() {
            ensure!(
                events.len() == expected && expected > 50,
                "statement incomplete"
            );
            return Ok(events);
        }
        ensure!(
            rows.len() == 50 && page["next"] == after,
            "invalid statement cursor"
        );
    }
}

pub(crate) fn race<T: Send>(
    n: usize,
    action: impl Fn(usize) -> Result<T> + Sync,
) -> Result<Vec<T>> {
    use std::sync::mpsc;
    thread::scope(|scope| {
        let (ready, wait) = mpsc::sync_channel(n);
        let action = &action;
        let mut handles = Vec::with_capacity(n);
        let limit = Duration::from_secs(5);
        for i in 0..n {
            let ready = ready.clone();
            handles.push(scope.spawn(move || {
                let (launch, start) = mpsc::sync_channel(1);
                ready.send(launch).context("barrier closed")?;
                start.recv_timeout(limit)?;
                action(i)
            }));
        }
        let starts = (0..n)
            .map(|_| wait.recv_timeout(limit))
            .collect::<std::result::Result<Vec<_>, _>>()?;
        for start in starts {
            start.send(())?;
        }
        handles
            .into_iter()
            .map(|h| h.join().map_err(|_| anyhow!("race worker aborted"))?)
            .collect()
    })
}

struct Policy {
    budget: Value,
    events: Vec<Value>,
    order: Value,
    receipt: Value,
}

fn reserve(
    nodes: [&Game; 2],
    key: &str,
    count: usize,
    allocation: Value,
    price: usize,
) -> Result<Policy> {
    let [left, right] = nodes;
    let admin = Some(key);
    let quote = left.call("admin.quote", allocation.clone(), admin, 200)?;
    ensure!(
        quote["total_cents"] == price && quote["slots"] == 1,
        "incorrect quote"
    );
    let cap = count * price;
    let mut budget = left.call(
        "admin.limit",
        json!({"enabled":true,"revision":0,"cap_cents":cap}),
        admin,
        200,
    )?;
    ensure!(
        budget["revision"] == 1 && budget["reserved_cents"] == 0,
        "unexpected initial policy"
    );
    let order = |request: Value| json!({"revision":1,"period":budget["period"],"allocation":allocation,"expected_cents":price,"request_id":request});
    let mut receipts = vec![];
    for i in 0..count - 1 {
        receipts.push(nodes[i % 2].call(
            "admin.reserve",
            order(json!(format!("block-{i}"))),
            admin,
            200,
        )?);
    }
    let results = race(8, |i| {
        nodes[i % 2].call_any(
            "admin.reserve",
            order(json!(format!("last-{}", i / 2))),
            admin,
            &[200, 409],
        )
    })?;
    let exceeded = json!({"error":"budget_exceeded"});
    ensure!(
        results.as_chunks::<2>().0.iter().all(|[a, b]| a == b)
            && results.iter().filter(|r| **r == exceeded).count() == 6,
        "lost or repeated reservation"
    );
    let receipt = results
        .into_iter()
        .find(|r| r != &exceeded)
        .context("no winning order")?;
    receipts.push(receipt.clone());
    let events = statement(right, key, count + 1)?;
    ensure!(
        events[0]["kind"] == "limit" && events.len() == receipts.len() + 1,
        "missing policy entry"
    );
    for (i, (event, result)) in events[1..].iter().zip(receipts).enumerate() {
        ensure!(
            result
                == json!({"id":event["id"],"request_id":event["request_id"],"period":budget["period"],"amount_cents":price,"slots_added":1})
                && event["kind"] == "reserve"
                && event["delta_cents"] == price
                && event["reserved_cents"] == (i + 1) * price
                && event["slots"] == i + 1
                && event["details"] == json!({"allocation":allocation,"quote":quote}),
            "inconsistent booking history"
        );
    }
    let order = order(receipt["request_id"].clone());
    budget["reserved_cents"] = json!(cap);
    budget["remaining_cents"] = json!(0);
    budget["slots"] = json!(count);
    budget["threshold"] = json!(100);
    for node in nodes {
        ensure!(
            node.call("admin.budget", json!({}), admin, 200)? == budget,
            "unexpected budget"
        );
    }
    Ok(Policy {
        budget,
        events,
        order,
        receipt,
    })
}

struct Active {
    players: [Value; 2],
    first: Value,
    blocked_rule: Value,
    waiting: Value,
}

fn fill(nodes: [&Game; 2], slots: usize) -> Result<Active> {
    let register = || nodes[0].register();
    for i in 0..slots - 1 {
        recovery::begin(nodes[i % 2], token(&register()?)?, token(&register()?)?)?;
    }
    let pairs = (0..4)
        .map(|_| Ok([register()?, register()?]))
        .collect::<Result<Vec<_>>>()?;
    let rule = |i: usize| json!({"region":format!("pair-{i}"),"turn_seconds":300});
    for (i, pair) in pairs.iter().enumerate() {
        ensure!(
            nodes[i % 2].call("queue.join", rule(i), Some(token(&pair[0])?), 200)?["state"]
                == "queued",
            "expected queued player"
        );
    }
    let join = |i: usize| {
        nodes[i % 2].call_any(
            "queue.join",
            rule(i),
            Some(token(&pairs[i][1])?),
            &[200, 429],
        )
    };
    let results = race(4, join)?;
    let full = json!({"error":"capacity_full"});
    ensure!(
        results.iter().filter(|r| **r == full).count() == 3,
        "capacity not enforced"
    );
    let winner = results
        .iter()
        .position(|r| *r != full)
        .context("no winning pair")?;
    let blocked = results
        .iter()
        .position(|r| *r == full)
        .context("no blocked pair")?;
    let id = &results[winner]["match_id"];
    ensure!(results[winner]["state"] == "ready", "unexpected pairing");
    let g = nodes[winner % 2];
    let mut ready = Value::Null;
    for account in &pairs[winner] {
        ready = g.call(
            "match.ready",
            json!({"match_id":id,"accept":true}),
            Some(token(account)?),
            200,
        )?;
    }
    ensure!(ready["state"] == "playing", "match not playing");
    let first = g.call(
        "match.move",
        json!({"match_id":id,"version":0,"take":3}),
        Some(token(&pairs[winner][0])?),
        200,
    )?;
    ensure!(join(blocked)? == full, "over-admission");
    Ok(Active {
        players: pairs[winner].clone(),
        first,
        blocked_rule: rule(blocked),
        waiting: pairs[blocked][1].clone(),
    })
}

fn load(
    nodes: [&Game; 2],
    key: &str,
    count: usize,
    ha: bool,
    price: usize,
) -> Result<(Policy, Active)> {
    let allocation = json!({"plan":"shared","units":1,"storage_gib":usize::from(ha),"egress_gib":0,"backup_gib":0,"ha":ha});
    let mut policy = reserve(nodes, key, count, allocation, price)?;
    let active = fill(nodes, count)?;
    policy.budget["active"] = json!(count);
    for g in nodes {
        ensure!(
            g.call("admin.budget", json!({}), Some(key), 200)? == policy.budget
                && g.call("admin.overview", json!({}), Some(key), 200)?["playing"] == count,
            "inconsistent capacity"
        );
    }
    Ok((policy, active))
}

fn verify(g: &Game, key: &str, mut policy: Policy, active: Active) -> Result<()> {
    let admin = Some(key);
    ensure!(
        g.call("admin.overview", json!({}), admin, 200)?["sessions"] == 0,
        "existing sessions"
    );
    ensure!(
        g.call("admin.reserve", policy.order.clone(), admin, 200)? == policy.receipt,
        "receipt mismatch"
    );
    policy.order["request_id"] = json!("extra");
    ensure!(
        g.call("admin.reserve", policy.order, admin, 409)? == json!({"error":"budget_exceeded"})
            && g.call("admin.budget", json!({}), admin, 200)? == policy.budget
            && statement(g, key, policy.events.len())? == policy.events,
        "restored policy changed"
    );
    let [first, second, waiting] = [
        recovery::sign_in(g, &active.players[0])?,
        recovery::sign_in(g, &active.players[1])?,
        recovery::sign_in(g, &active.waiting)?,
    ];
    ensure!(
        g.call(
            "queue.join",
            active.blocked_rule.clone(),
            Some(token(&waiting)?),
            429
        )? == json!({"error":"capacity_full"}),
        "queue not full"
    );
    recovery::finish(g, token(&first)?, token(&second)?, &active.first)?;
    let mut released = policy.budget.clone();
    released["active"] = json!(
        policy.budget["active"]
            .as_u64()
            .context("missing active count")?
            .checked_sub(1)
            .context("no active matches")?
    );
    ensure!(
        g.call("admin.budget", json!({}), admin, 200)? == released
            && g.call(
                "queue.join",
                active.blocked_rule,
                Some(token(&waiting)?),
                200
            )?["state"]
                == "ready"
            && g.call("admin.budget", json!({}), admin, 200)? == policy.budget,
        "slot reuse failed"
    );
    Ok(())
}

pub fn projects(root: &Path, args: &[String]) -> Result<()> {
    ensure!(args.is_empty(), "Usage: cargo xtask projects");
    let cluster = Cluster::new()?;
    let projects = Projects::provision(root, &cluster)?;
    let clients = projects.clients();
    let first = projects.game("first", ROLE)?;
    let second = projects.game("second", B)?;
    let [ka, kb] = [
        &first["KELDRYON_ADMIN_TOKEN"],
        &second["KELDRYON_ADMIN_TOKEN"],
    ];
    let binary = game::binary(root);
    let other = Game::start(&binary, &second)?;
    let left = Game::start(&binary, &first)?;
    let right = Game::start(&binary, &first)?;
    let a = left.register()?;
    let b = other.call("auth.register", json!({"name":a["name"]}), None, 200)?;
    for (g, own, foreign, wrong) in [(&right, &a, &b, kb), (&other, &b, &a, ka)] {
        let login = |p: &Value| json!({"name":p["name"],"secret":p["secret"]});
        ensure!(
            g.call("auth.me", json!({}), Some(token(own)?), 200)?["id"] == own["id"]
                && g.call("auth.login", login(own), None, 200)?["id"] == own["id"],
            "own player denied"
        );
        g.call("auth.me", json!({}), Some(token(foreign)?), 401)?;
        g.call("auth.login", login(foreign), None, 401)?;
        g.call("admin.statement", json!({}), Some(wrong), 401)?;
        g.call(
            "admin.limit",
            json!({"revision":0,"enabled":true,"cap_cents":1}),
            Some(wrong),
            401,
        )?;
    }
    println!("Database roles, operator keys and player isolation OK");
    let ((mut policy, active), (peer, _)) = thread::scope(|scope| -> Result<_> {
        let a = scope.spawn(|| load([&left, &right], ka, 50, false, 550));
        let b = scope.spawn(|| load([&other, &other], kb, 52, true, 1108));
        Ok((
            a.join().map_err(|_| anyhow!("first project aborted"))??,
            b.join().map_err(|_| anyhow!("second project aborted"))??,
        ))
    })?;
    for (g, key, snapshot) in [(&other, kb, &peer), (&left, ka, &policy)] {
        ensure!(
            statement(g, key, snapshot.events.len())? == snapshot.events
                && g.call("admin.budget", json!({}), Some(key), 200)? == snapshot.budget,
            "project history changed"
        );
    }
    let mut export = tempfile::tempfile_in(cluster.path())?;
    serde_json::to_writer(&mut export, &policy.events)?;
    println!("Concurrent reservations and matches at both caps OK");
    right.stop()?;
    left.stop()?;
    other.stop()?;
    let archive = cluster.path().join("project.dump");
    let sessions = "SELECT count(*) FROM keldryon.sessions";
    ensure!(
        clients.sql("first", sessions)?.parse::<u64>()? > 0,
        "missing source sessions"
    );
    clients.dump(&archive, "first")?;
    crate::offline::private(&archive.metadata()?, 0o600)?;
    clients.import(&archive, "recovered", |mut cmd| {
        // No other project may connect even while the import is in progress.
        projects.isolate("recovered", ROLE, B)?;
        clients.stream(cmd.stdout(Stdio::null()), IMPORT_FAILED)
    })?;
    ensure!(
        clients.sql("recovered", sessions)? == "0",
        "restored sessions"
    );
    let restored = projects.game("recovered", ROLE)?;
    let g = Game::start(&binary, &restored)?;
    for old in [ka, kb] {
        g.call("admin.budget", json!({}), Some(old), 401)?;
    }
    export.rewind()?;
    policy.events = serde_json::from_reader(&mut export)?;
    verify(&g, &restored["KELDRYON_ADMIN_TOKEN"], policy, active)?;
    g.stop()?;
    drop(export);
    drop(projects);
    cluster.close()?;
    println!("Project restore, complete statement, session reset and slot reuse OK");
    Ok(())
}
