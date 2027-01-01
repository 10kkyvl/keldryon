//! Check the source, project and player limits against two processes sharing a database.
use super::edge::wire;
use super::*;
use crate::database::projects::Projects;
use std::{
    io::{BufReader, Read, Write},
    sync::Barrier,
    time::{Duration, Instant},
};

fn request(
    g: &Game,
    op: &str,
    body: &Value,
    source: Option<&str>,
    token: Option<&str>,
    expected: &[u16],
    retry: Option<u16>,
) -> Result<Value> {
    let mut stream = crate::game::connect(g.port)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let (path, bytes) = if op.is_empty() {
        ("/v1/guest".into(), vec![])
    } else {
        (format!("/v1/rpc/{op}"), serde_json::to_vec(body)?)
    };
    write!(
        stream,
        "POST {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
        bytes.len()
    )?;
    if let Some(source) = source {
        write!(stream, "X-Forwarded-For: {source}\r\n")?;
    }
    if let Some(token) = token {
        write!(stream, "Authorization: Bearer {token}\r\n")?;
    }
    stream.write_all(b"\r\n")?;
    stream.write_all(&bytes)?;
    let mut reader = BufReader::new(stream);
    let raw = wire::headers(&mut reader)?;
    let mut fields = [httparse::EMPTY_HEADER; 32];
    let mut response = httparse::Response::new(&mut fields);
    ensure!(
        response.parse(&raw)?.is_complete() && response.code.is_some_and(|s| expected.contains(&s)),
        "Unexpected admission status for {path}"
    );
    let mut bytes = vec![0; wire::length(response.headers)?];
    reader.read_exact(&mut bytes)?;
    let result = if op.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes)?
    };
    if let Some(retry) = retry {
        let headers = response
            .headers
            .iter()
            .filter(|h| h.name.eq_ignore_ascii_case("Retry-After"))
            .map(|h| h.value)
            .collect::<Vec<_>>();
        ensure!(
            headers == [retry.to_string().as_bytes()],
            "Incorrect Retry-After"
        );
        ensure!(
            if op.is_empty() {
                bytes == b"rate_limited"
            } else {
                result == json!({"error":"rate_limited"})
            },
            "Missing rate-limit marker"
        );
    }
    Ok(result)
}

fn timeout_test(
    g: &Game,
    player: &Value,
    sql: impl Fn(&str) -> Result<String> + Sync,
) -> Result<()> {
    // Keep the row locked until the actual RPC has abandoned its SQL statement.
    let hold = r#"        SET LOCAL statement_timeout='7s';
        CREATE FUNCTION pg_temp.wait_for_admission() RETURNS text LANGUAGE plpgsql AS $$
        DECLARE
            deadline timestamptz := clock_timestamp() + interval '5 seconds';
            waiter integer;
        BEGIN
            PERFORM 1 FROM keldryon.request_windows WHERE subject=-1 FOR UPDATE;
            PERFORM pg_advisory_xact_lock(384271, 70);
            LOOP
                SELECT pid INTO waiter FROM pg_locks
                 WHERE NOT granted AND pg_backend_pid() = ANY(pg_blocking_pids(pid))
                 LIMIT 1;
                EXIT WHEN waiter IS NOT NULL;
                IF clock_timestamp() > deadline THEN RETURN 'missing'; END IF;
                PERFORM pg_sleep(0.01);
            END LOOP;
            deadline := clock_timestamp() + interval '3 seconds';
            WHILE pg_backend_pid() = ANY(pg_blocking_pids(waiter)) LOOP
                IF clock_timestamp() > deadline THEN RETURN 'leaked'; END IF;
                PERFORM pg_sleep(0.01);
            END LOOP;
            RETURN 'released';
        END $$;
        SELECT pg_temp.wait_for_admission();
"#;
    let counter = "SELECT used FROM keldryon.request_windows WHERE subject=-1";
    let before = sql(counter)?;
    let token = player["token"].as_str();
    thread::scope(|scope| -> Result<()> {
        let blocked = scope.spawn(|| sql(hold));
        let deadline = Instant::now() + Duration::from_secs(4);
        while sql("SELECT pg_try_advisory_xact_lock(384271,70)")? == "t" {
            ensure!(
                Instant::now() < deadline && !blocked.is_finished(),
                "Missing admission lock"
            );
            thread::sleep(Duration::from_millis(10));
        }
        let denied = g.call("auth.me", json!({}), token, 503)?;
        let outcome = blocked
            .join()
            .map_err(|_| anyhow::anyhow!("Lock fixture interrupted"))??;
        ensure!(
            outcome == "released" && denied == json!({"error":"unavailable"}),
            "Admission wait leaked or succeeded"
        );
        Ok(())
    })?;
    ensure!(sql(counter)? == before, "Denied request consumed a permit");
    ensure!(
        g.call("auth.me", json!({}), token, 200)?["id"] == player["id"],
        "Login lost after timeout"
    );
    Ok(())
}

pub fn admission(root: &Path, args: &[String]) -> Result<()> {
    ensure!(args.is_empty(), "Usage: cargo xtask admission");
    let cluster = Cluster::new()?;
    let projects = Projects::provision(root, &cluster)?;
    let sql = |q: &str| projects.sql("first", USER, q);
    let mut env = projects.game("first", USER)?;
    let mut neighbor = projects.game("second", "second_game")?;
    for vars in [&mut env, &mut neighbor] {
        vars.insert("KELDRYON_RATE_LIMITS".into(), "1".into());
    }
    let bin = binary(root);
    let direct = Game::start(&bin, &env)?;
    env.insert("KELDRYON_TRUSTED_PROXY".into(), "127.0.0.1".into());
    let other = Game::start(&bin, &env)?;
    let isolated = Game::start(&bin, &neighbor)?;
    let guest = |g: &Game, source: Option<&str>, status, retry| {
        request(g, "", &Value::Null, source, None, &[status], retry)
    };
    for n in 1..=24 {
        guest(&direct, Some(&format!("192.0.2.{n}")), 201, None)?;
    }
    guest(&direct, Some("192.0.2.50"), 429, Some(10))?;
    guest(&other, Some("192.0.2.1, 192.0.2.2"), 400, None)?;
    guest(&other, None, 400, None)?;
    guest(&other, Some("192.0.2.1"), 201, None)?;
    let player = direct.register()?;
    let login = json!({"name":player["name"],"secret":player["secret"]});
    for _ in 0..5 {
        direct.call("auth.login", login.clone(), None, 200)?;
    }
    let count = "SELECT count(*) FROM keldryon.sessions";
    let before = sql(count)?;
    request(&direct, "auth.login", &login, None, None, &[429], Some(10))?;
    ensure!(sql(count)? == before, "Source limit created a session");
    timeout_test(&direct, &player, sql)?;
    let second = request(
        &other,
        "auth.login",
        &login,
        Some("192.0.2.2"),
        None,
        &[200],
        None,
    )?;
    let peer = request(
        &other,
        "auth.register",
        &json!({"name":"neighbor"}),
        Some("192.0.2.3"),
        None,
        &[200],
        None,
    )?;
    let id = &player["id"];
    let token = player["token"].as_str();
    let alternate = second["token"].as_str();
    let neighbor = peer["token"].as_str();
    direct.call("auth.me", json!({}), token, 200)?;
    sql(&format!(
        "UPDATE keldryon.request_windows SET used=239 WHERE subject={id}"
    ))?;
    let gate = Barrier::new(2);
    let replies = thread::scope(|scope| -> Result<_> {
        let first = scope.spawn(|| {
            gate.wait();
            direct.call_any("auth.me", json!({}), token, &[200, 429])
        });
        gate.wait();
        let second = request(
            &other,
            "auth.me",
            &json!({}),
            Some("192.0.2.4"),
            alternate,
            &[200, 429],
            None,
        )?;
        Ok([
            first
                .join()
                .map_err(|_| anyhow::anyhow!("Admission race interrupted"))??,
            second,
        ])
    })?;
    let usage = format!("SELECT used FROM keldryon.request_windows WHERE subject={id}");
    ensure!(
        replies.iter().filter(|r| r["id"] == *id).count() == 1
            && replies.contains(&json!({"error":"rate_limited"}))
            && sql(&usage)? == "240",
        "Last player permit not exclusive"
    );
    request(
        &other,
        "auth.me",
        &json!({}),
        Some("192.0.2.5"),
        alternate,
        &[429],
        Some(60),
    )?;
    direct.call("auth.me", json!({}), neighbor, 200)?;
    sql(&format!(
        "UPDATE keldryon.request_windows SET expires_at=statement_timestamp() WHERE subject={id}"
    ))?;
    direct.call("auth.me", json!({}), token, 200)?;
    ensure!(sql(&usage)? == "1", "Player window did not reset");
    sql("UPDATE keldryon.request_windows SET used=119 WHERE subject=-2")?;
    request(
        &other,
        "auth.login",
        &login,
        Some("192.0.2.6"),
        None,
        &[200],
        None,
    )?;
    let before = sql(count)?;
    request(
        &other,
        "auth.login",
        &login,
        Some("192.0.2.7"),
        None,
        &[429],
        Some(60),
    )?;
    ensure!(sql(count)? == before, "Project limit created session");
    sql("UPDATE keldryon.request_windows SET used=5999 WHERE subject=-1")?;
    direct.call("auth.me", json!({}), neighbor, 200)?;
    request(
        &other,
        "auth.me",
        &json!({}),
        Some("192.0.2.8"),
        neighbor,
        &[429],
        Some(60),
    )?;
    ensure!(
        isolated.register()?["id"].as_u64().is_some_and(|v| v > 0),
        "Neighbor game rate limited"
    );
    sql("UPDATE keldryon.request_windows SET expires_at=statement_timestamp()")?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while sql("SELECT count(*) FROM keldryon.request_windows")? != "0" {
        ensure!(Instant::now() < deadline, "Expired windows retained");
        thread::sleep(Duration::from_millis(50));
    }
    direct.call("auth.me", json!({}), neighbor, 200)?;
    isolated.stop()?;
    other.stop()?;
    direct.stop()?;
    drop(projects);
    cluster.close()?;
    println!(
        "Admission OK for source, proxy, two sessions, two workers, isolated game and cleanup"
    );
    Ok(())
}
