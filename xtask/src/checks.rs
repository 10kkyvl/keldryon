use crate::{
    game::{self, Env, Game, binary, connect, http},
    pg::Cluster,
    process::{output, status},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    path::Path,
    process::{Command, Stdio},
};
use tempfile::{Builder, NamedTempFile};

pub fn local() -> Env {
    Env::from([
        ("KELDRYON_PORT".into(), "0".into()),
        ("KELDRYON_HOST".into(), "127.0.0.1".into()),
    ])
}

pub fn startup(root: &Path) -> Result<()> {
    let bin = binary(root);
    let env = local();
    for (key, value) in [
        ("KELDRYON_HOST", "0.0.0.0"),
        ("KELDRYON_PORT", "65536"),
        ("KELDRYON_PORT", "abc"),
        ("KELDRYON_ADMIN_TOKEN", "synthetic"),
        ("KELDRYON_CONTAINER", "true"),
        ("KELDRYON_RATE_LIMITS", "yes"),
        ("KELDRYON_METRICS", "1"),
        ("KELDRYON_METRICS", "yes"),
        ("KELDRYON_ARENA_RESUME", "on"),
        ("KELDRYON_ARENA_RESUME", "1"),
        ("KELDRYON_TRUSTED_PROXY", "127.0.0.1"),
    ] {
        let result = output(
            Command::new(&bin)
                .env_clear()
                .envs(&env)
                .env(key, value)
                .stdin(Stdio::null()),
            5,
        )?;
        ensure!(
            !result.status.success()
                && result.stdout.is_empty()
                && String::from_utf8_lossy(&result.stderr).contains(key),
            "Bad setting accepted or not diagnosed: {key}"
        );
    }
    let game = Game::start(&bin, &env)?;
    let mut pending = connect(game.port)?;
    let (_, ticket) = http(
        game.port,
        b"POST /v1/guest HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\n\r\n",
        &[201],
    )?;
    ensure!(
        ticket.len() == 32 && ticket.iter().all(u8::is_ascii_hexdigit),
        "Unexpected guest ticket"
    );
    let mut socket = BufReader::new(connect(game.port)?);
    let mut key = [0u8; 16];
    getrandom::fill(&mut key).map_err(|_| anyhow::anyhow!("Missing entropy"))?;
    use base64::{Engine, engine::general_purpose::STANDARD};
    write!(
        socket.get_mut(),
        "GET /v1/ws HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {}\r\nAuthorization: Bearer {}\r\n\r\n",
        STANDARD.encode(key),
        std::str::from_utf8(&ticket)?
    )?;
    let mut line = String::new();
    socket.read_line(&mut line)?;
    ensure!(line.starts_with("HTTP/1.1 101 "), "Expected guest upgrade");
    pending.write_all(b"GET /")?;
    ensure!(
        http(
            game.port,
            b"GET /healthz HTTP/1.1\r\nHost: localhost\r\n\r\n",
            &[200]
        )?
        .1 == b"ok\n",
        "Missing health response"
    );
    game.stop()?;
    println!("config, health and shutdown OK");
    Ok(())
}

pub fn guest(root: &Path, args: &[String]) -> Result<()> {
    ensure!(
        args.is_empty() || args == ["--expired"],
        "Usage: cargo xtask guest [--expired]"
    );
    let node = |argv: &[&str], limit| {
        let mut cmd = Command::new("node");
        cmd.env_clear()
            .env("PATH", env::var_os("PATH").unwrap_or_default())
            .current_dir(root)
            .args(argv);
        ensure!(
            status(&mut cmd, limit)?.success(),
            "Node guest check failed"
        );
        Ok::<_, anyhow::Error>(())
    };
    node(&["--test", "sdk/guest.test.mjs"], 25)?;
    let mut env = local();
    let bin = binary(root);
    let game = Game::start(&bin, &env)?;
    let port = game.port.to_string();
    let mut argv = vec!["sdk/guest.mjs", &port];
    if !args.is_empty() {
        argv.push("--expired");
    }
    node(&argv, 60)?;
    node(&["sdk/unstable.mjs", &port], 30)?;
    game.stop()?;
    env.insert("KELDRYON_RATE_LIMITS".into(), "1".into());
    let game = Game::start(&bin, &env)?;
    node(&["sdk/admission.mjs", &game.port.to_string()], 20)?;
    game.stop()
}

pub fn token() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| anyhow::anyhow!("Missing entropy"))?;
    Ok(bytes.iter().map(|x| format!("{x:02x}")).collect())
}

pub fn accounts(pg: &Cluster, db: &str, role: &str) -> Result<Env> {
    let mut e = local();
    e.insert("KELDRYON_DATABASE_URL".into(), pg.url(db, role));
    e.insert("KELDRYON_ADMIN_TOKEN".into(), token()?);
    Ok(e)
}

pub fn diagnose(bin: &Path, env: &Env, expect: &str) -> Result<Value> {
    let tmp = Builder::new().prefix("game folder ").tempdir()?;
    let out = output(
        Command::new(bin)
            .arg("doctor")
            .env_clear()
            .envs(env)
            .current_dir(tmp.path()),
        10,
    )?;
    ensure!(
        tmp.path().read_dir()?.next().is_none(),
        "Doctor changed its working directory"
    );
    ensure!(
        out.status.success() == matches!(expect, "guest" | "accounts"),
        "Unexpected doctor exit for {expect}"
    );
    for part in [&out.stdout, &out.stderr] {
        for forbidden in ["private_value", "password=", "host=", "127.0.0.1"] {
            ensure!(
                !String::from_utf8_lossy(part).contains(forbidden),
                "Private diagnostic output"
            );
        }
    }
    let reply: Value = serde_json::from_slice(if out.stdout.is_empty() {
        &out.stderr
    } else {
        &out.stdout
    })?;
    let reason = reply
        .get("mode")
        .or_else(|| reply.get("reason"))
        .and_then(Value::as_str);
    ensure!(
        reason.is_some_and(|s| s.contains(expect)),
        "Expected doctor report: {expect}"
    );
    Ok(reply)
}

pub fn doctor(root: &Path, args: &[String]) -> Result<()> {
    ensure!(
        args.is_empty() || args == ["--test"],
        "Usage: cargo xtask doctor [--test]"
    );
    let re = regex::Regex::new(r"^\w+ (\d+\.\d+\.\d+)")?;
    for tool in ["rustc", "cargo"] {
        let result = output(
            Command::new(tool).arg("--version").env_clear().envs(
                env::vars_os().filter(|(k, _)| !k.to_string_lossy().starts_with("KELDRYON_")),
            ),
            8,
        )?;
        let version = String::from_utf8(result.stdout)?;
        ensure!(result.status.success(), "Check {tool} --version");
        println!(
            "{tool} {}",
            &re.captures(&version).context("Expected stable Rust")?[1]
        );
    }
    let bin = binary(root);
    ensure!(bin.is_file(), "Build first with cargo build --locked");
    if args.is_empty() {
        let result = output(Command::new(bin).arg("doctor"), 10)?;
        let report = if result.stdout.is_empty() {
            result.stderr
        } else {
            result.stdout
        };
        println!("{}", String::from_utf8(report)?.trim());
        ensure!(result.status.success(), "Server diagnostic failed");
        return Ok(());
    }
    let busy = TcpListener::bind(("127.0.0.1", 0))?;
    let mut env = local();
    env.insert(
        "KELDRYON_PORT".into(),
        busy.local_addr()?.port().to_string(),
    );
    diagnose(&bin, &env, "port busy")?;
    drop(busy);
    for _ in 0..2 {
        diagnose(&bin, &local(), "guest")?;
    }
    for (k, expected) in [
        ("KELDRYON_PORT", "KELDRYON_PORT"),
        ("KELDRYON_DATABASE_URL", "invalid database"),
        ("KELDRYON_RATE_LIMITS", "KELDRYON_RATE_LIMITS"),
    ] {
        let mut test = local();
        test.insert(k.into(), "private_value".into());
        diagnose(&bin, &test, expected)?;
    }
    let pg = Cluster::new()?;
    pg.sql("postgres", "CREATE ROLE keldryon LOGIN")?;
    pg.sql(
        "postgres",
        "CREATE DATABASE first OWNER keldryon TEMPLATE template0",
    )?;
    let mut env = accounts(&pg, "first", "keldryon")?;
    let secret = token()?;
    let mut input = NamedTempFile::new_in(pg.path())?;
    writeln!(input, "ALTER ROLE keldryon PASSWORD '{secret}';")?;
    ensure!(
        output(
            pg.command("psql")
                .args(["-Xqw", "-v", "ON_ERROR_STOP=1", "-d", "postgres"])
                .stdin(input.reopen()?),
            10
        )?
        .status
        .success(),
        "Role setup failed"
    );
    let hba = pg.path().join("data/pg_hba.conf");
    fs::write(
        hba,
        "local all bootstrap trust\nlocal all all scram-sha-256\n",
    )?;
    ensure!(
        pg.sql("postgres", "SELECT pg_reload_conf()")? == "t",
        "Reload failed"
    );
    let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while pg.sql_as("first", "keldryon", "SELECT 1").is_ok() {
        ensure!(
            std::time::Instant::now() < end,
            "Password authentication inactive"
        );
    }
    env.get_mut("KELDRYON_DATABASE_URL")
        .context("Missing disposable database")?
        .push_str(&format!(" password={secret}"));
    game::migrate(&bin, &env)?;
    for (key, value) in [
        ("KELDRYON_NODE_NAME", "not-registered"),
        ("KELDRYON_NODE_REGION", "demo"),
        ("KELDRYON_NODE_SLOTS", "2"),
    ] {
        env.insert(key.into(), value.into());
    }
    let stamp = "SELECT version,applied_at FROM keldryon.schema_migrations ORDER BY version";
    let saved = pg.sql("first", stamp)?;
    for _ in 0..2 {
        ensure!(
            diagnose(&bin, &env, "accounts")?["postgres"]
                .as_u64()
                .context("Missing database version")?
                / 10000
                == 16,
            "Use PostgreSQL 16"
        );
    }
    ensure!(
        pg.sql("first", stamp)? == saved
            && pg.sql("first", "SELECT count(*) FROM keldryon.cluster_nodes")? == "0",
        "Doctor changed database state"
    );
    pg.sql(
        "first",
        "INSERT INTO keldryon.schema_migrations(version) VALUES(999)",
    )?;
    diagnose(&bin, &env, "unexpected schema")?;
    pg.sql("first","DELETE FROM keldryon.schema_migrations WHERE version >= (SELECT max(version) FROM keldryon.schema_migrations WHERE version < 999)")?;
    diagnose(&bin, &env, "back up first")?;
    ensure!(
        pg.sql("first", stamp)?
            == saved
                .rsplit_once('\n')
                .context("Missing migration history")?
                .0,
        "Unexpected history change"
    );
    pg.close()?;
    println!("Doctor OK, clean folder, guest, busy port, settings and read-only schema checks");
    Ok(())
}

pub fn console(root: &Path) -> Result<()> {
    let pg = Cluster::new()?;
    let env = accounts(&pg, "postgres", "bootstrap")?;
    let owner = Some(env["KELDRYON_ADMIN_TOKEN"].as_str());
    let bin = binary(root);
    game::migrate(&bin, &env)?;
    let game = Game::start(&bin, &env)?;
    let id = game.register()?["id"].clone();
    for i in 0..26 {
        game.call(
            "admin.access",
            json!({"id":id,"disabled":i%2==0}),
            owner,
            200,
        )?;
    }
    let expected: Value = serde_json::from_str(&pg.sql(
        "postgres",
        "SELECT json_agg(i ORDER BY id DESC) FROM keldryon.incidents i WHERE action='admin.access'",
    )?)?;
    ensure!(
        expected.as_array().is_some_and(|rows| rows.len() == 52),
        "Unexpected incident count"
    );
    let a = game.register()?;
    let b = game.register()?;
    let actor = a["token"].as_str();
    let reader = b["token"].as_str();
    game.call("friend.request", json!({"player_id":b["id"]}), actor, 200)?;
    game.call("friend.accept", json!({"player_id":a["id"]}), reader, 200)?;
    let group = game.call("group.create", json!({"name":"Test"}), actor, 200)?;
    let mut req = group.clone();
    req["player_id"] = b["id"].clone();
    game.call("group.invite", req, actor, 200)?;
    game.call("group.accept", group.clone(), reader, 200)?;
    let mut req = group.clone();
    req["text"] = json!("<b>synthetic</b>");
    let message = game.call("chat.send", req, actor, 200)?;
    let mut req = group.clone();
    req["message_id"] = message["id"].clone();
    game.call("chat.report", req, reader, 200)?;
    let mut input = NamedTempFile::new_in(pg.path())?;
    serde_json::to_writer(
        &mut input,
        &json!({"key":owner,"player":a["name"],"expected":expected}),
    )?;
    ensure!(
        status(
            Command::new("node")
                .arg("tools/scenarios/console_roles.cjs")
                .arg(game.port.to_string())
                .stdin(input.reopen()?),
            50
        )?
        .success(),
        "Console browser check failed"
    );
    game.call("auth.me", json!({}), actor, 401)?;
    ensure!(
        game.call("chat.list", group, reader, 200)?["messages"] == json!([]),
        "Reported message remained"
    );
    ensure!(
        game.call("admin.staff", json!({}), owner, 200)?["staff"] == json!([]),
        "Staff still active"
    );
    ensure!(
        game.call("admin.budget", json!({}), owner, 200)?["cap_cents"] == 1000,
        "Budget mismatch"
    );
    game.stop()?;
    pg.close()?;
    println!("Console roles, revocation, report removal, budget and incident downloads OK");
    Ok(())
}
