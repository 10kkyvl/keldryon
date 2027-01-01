//! A lobby seat belongs to a current member and one authenticated connection.
use super::edge::wire;
use super::*;
use crate::database::{
    load::relay::{Guest, Socket},
    projects::Projects,
};
use std::{
    io::{BufReader, Read, Write},
    time::{Duration, Instant},
};
use tungstenite::handshake::{client::generate_key, derive_accept_key};

fn token(player: &Value) -> Result<&str> {
    player["token"].as_str().context("Missing login")
}
fn upgrade(
    g: &Game,
    player: &Value,
    lobby: i64,
    status: u16,
    extra: &str,
    path: &str,
) -> Result<Option<Guest>> {
    let mut stream = crate::game::connect(g.port)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let key = generate_key();
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {key}\r\nAuthorization: Bearer {}\r\nX-Keldryon-Lobby: {lobby}\r\n{extra}\r\n",
        token(player)?
    )?;
    let mut reader = BufReader::new(stream);
    let bytes = wire::headers(&mut reader)?;
    let mut fields = [httparse::EMPTY_HEADER; 64];
    let mut response = httparse::Response::new(&mut fields);
    ensure!(
        response.parse(&bytes)?.is_complete() && response.code == Some(status),
        "Lobby expected HTTP {status}, got {:?}",
        response.code
    );
    let field = |name: &str| {
        response
            .headers
            .iter()
            .find(|h| h.name.eq_ignore_ascii_case(name))
            .map(|h| h.value)
    };
    if status != 101 {
        ensure!(
            status != 429 || field("Retry-After") == Some(b"60".as_slice()),
            "Bad lobby retry window"
        );
        return Ok(None);
    }
    ensure!(
        field("Sec-WebSocket-Accept") == Some(derive_accept_key(key.as_bytes()).as_bytes()),
        "Bad lobby upgrade response"
    );
    let id = player["id"].as_u64().context("Missing player id")?;
    let mut connection = Guest {
        id,
        socket: Socket(reader),
    };
    ensure!(
        connection.read()? == json!({"event":"joined","lobby_id":lobby,"id":id}),
        "Lobby seat mismatch"
    );
    Ok(Some(connection))
}

fn ended(mut player: Guest) -> Result<()> {
    let mut data = [0u8];
    match player.socket.0.read(&mut data) {
        Ok(0) => Ok(()),
        Ok(1) if data[0] == 0x88 => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => Ok(()),
        _ => bail!("Unexpected delivery after losing lobby access"),
    }
}

fn say(sender: &mut Guest, text: &str, other: Option<&mut Guest>) -> Result<()> {
    let event = json!({"event":"message","from":sender.id,"text":text});
    ensure!(
        sender.call(json!({"op":"say","text":text}))? == event,
        "Incorrect lobby sender"
    );
    if let Some(peer) = other {
        ensure!(peer.read()? == event, "Lobby message lost");
    }
    Ok(())
}

fn expire(
    g: &Game,
    sql: impl Fn(&str) -> Result<String> + Sync,
    member: &Value,
    lobby: i64,
) -> Result<()> {
    // Move the session deadline only after the upgrade has reached the shared lock.
    let id = member["id"].as_u64().context("Missing member id")?;
    let hold = format!(
        r#"        DO $$
        DECLARE deadline timestamptz := clock_timestamp() + interval '4 seconds';
        BEGIN
            PERFORM pg_advisory_xact_lock(384271, 6);
            WHILE NOT EXISTS (
                SELECT FROM pg_locks WHERE locktype = 'advisory' AND NOT granted
                  AND classid = 384271 AND objid = 6 AND mode = 'ShareLock'
                  AND pg_backend_pid() = ANY(pg_blocking_pids(pid))
            ) LOOP
                IF clock_timestamp() > deadline THEN RAISE EXCEPTION 'No upgrade'; END IF;
                PERFORM pg_sleep(0.01);
            END LOOP;
            UPDATE keldryon.sessions SET expires_at = now() WHERE account_id = {id};
        END $$;
"#
    );
    thread::scope(|scope| -> Result<()> {
        let blocked = scope.spawn(|| sql(&hold));
        let deadline = Instant::now() + Duration::from_secs(4);
        while sql("SELECT pg_try_advisory_xact_lock(384271, 6)")? == "t" {
            ensure!(
                !blocked.is_finished() && Instant::now() < deadline,
                "Missing lobby lock"
            );
            thread::sleep(Duration::from_millis(10));
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        upgrade(g, member, lobby, 401, "", "/lobby")?;
        blocked
            .join()
            .map_err(|_| anyhow::anyhow!("Upgrade interrupted"))??;
        ensure!(Instant::now() <= deadline, "Lobby expiry stalled");
        Ok(())
    })
}

fn broadcast(guests: &mut [Guest; 2], room: &Value, who: usize) -> Result<()> {
    let text = format!("{who:0128}");
    let event = json!({"event":"message","room":room,"from":guests[who].id,"text":text});
    guests[who].socket.send(&Socket::frame(
        &json!({"op":"say","room":room,"text":text}),
    )?)?;
    for peer in guests {
        ensure!(peer.read()? == event, "Guest relay lost isolation");
    }
    Ok(())
}

fn check(g: &Game, remote: &Game, admin: &str, projects: &Projects<'_>) -> Result<()> {
    let sql = |q: &str| projects.sql("first", USER, q);
    let enter = |p: &Value, id| upgrade(g, p, id, 101, "", "/lobby")?.context("No lobby seat");
    let reject = |p: &Value, id, status| upgrade(g, p, id, status, "", "/lobby");
    let call = |op: &str, body: Value, p: &Value| g.call(op, body, Some(token(p)?), 200);
    let other_call = |op: &str, body: Value, p: &Value| remote.call(op, body, Some(token(p)?), 200);
    let owner = g.register()?;
    let initial = g.register()?;
    let outsider = g.register()?;
    let other = g.register()?;
    let key = call("lobby.create", json!({"capacity":2}), &owner)?;
    let lobby = key["lobby_id"].as_i64().context("Missing lobby")?;
    let neighbor = call("lobby.create", json!({"capacity":2}), &other)?["lobby_id"]
        .as_i64()
        .context("Missing neighbor")?;
    let invitation = json!({"lobby_id":lobby,"account_id":initial["id"]});
    call("lobby.invite", invitation.clone(), &owner)?;
    reject(&initial, lobby, 403)?;
    ensure!(
        call("lobby.join", key.clone(), &initial)? == key,
        "Member join failed"
    );
    expire(g, sql, &initial, lobby)?;
    g.call("auth.me", json!({}), Some(token(&initial)?), 401)?;
    let login = || {
        g.call(
            "auth.login",
            json!({"name":initial["name"],"secret":initial["secret"]}),
            None,
            200,
        )
    };
    let member = login()?;
    ensure!(
        call("lobby.current", json!({}), &member)? == key,
        "Membership lost after login"
    );
    reject(&outsider, lobby, 403)?;
    reject(&other, lobby, 403)?;
    reject(&owner, 0, 400)?;
    upgrade(g, &owner, lobby, 400, "X-Keldryon-Lobby: 1\r\n", "/lobby")?;
    upgrade(
        g,
        &owner,
        lobby,
        401,
        "Authorization: Bearer invalid\r\n",
        "/lobby",
    )?;
    upgrade(g, &owner, lobby, 401, "", "/v1/ws")?;
    let (_,ticket)=crate::game::http(g.port,b"POST /v1/guest HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",&[201])?;
    reject(&json!({"token":std::str::from_utf8(&ticket)?}), lobby, 401)?;
    let mut a = enter(&owner, lobby)?;
    let mut b = enter(&member, lobby)?;
    let mut c = enter(&other, neighbor)?;
    let mut guests = [Guest::new(g.port)?, Guest::new(g.port)?];
    let room = guests[0].call(json!({"op":"create"}))?["room"].clone();
    ensure!(
        guests[1].call(json!({"op":"join","room":room}))? == json!({"event":"joined","room":room}),
        "Guest join failed"
    );
    for (field, value) in [
        ("from", owner["id"].clone()),
        ("lobby_id", json!(neighbor)),
        ("room", room.clone()),
    ] {
        let mut body = json!({"op":"say","text":"test"});
        body[field] = value;
        ensure!(
            b.call(body)? == json!({"event":"error","code":"invalid_command"}),
            "Unexpected client-controlled lobby field"
        );
    }
    for text in [String::new(), "é".repeat(513)] {
        ensure!(
            b.call(json!({"op":"say","text":text}))?
                == json!({"event":"error","code":"invalid_text"}),
            "Lobby accepted invalid text"
        );
    }
    say(&mut b, &"é".repeat(512), Some(&mut a))?;
    say(&mut a, "reply", Some(&mut b))?;
    say(&mut c, "separate", None)?;
    broadcast(&mut guests, &room, 1)?;
    let mut replacement = enter(&member, lobby)?;
    ended(b)?;
    say(&mut a, "replacement", Some(&mut replacement))?;
    ensure!(
        other_call("lobby.leave", key.clone(), &member)? == json!({"left":true}),
        "Member failed to leave"
    );
    reject(&member, lobby, 403)?;
    call("lobby.invite", invitation, &owner)?;
    call("lobby.join", key, &member)?;
    say(&mut a, "new seat only", None)?;
    ended(replacement)?;
    let mut b = enter(&member, lobby)?;
    say(&mut b, "returned", Some(&mut a))?;
    let session = call("auth.sessions", json!({}), &member)?["sessions"][0].clone();
    let next = login()?;
    ensure!(
        other_call("auth.revoke", json!({"id":session["id"]}), &next)? == json!({"revoked":true}),
        "No revocation"
    );
    say(&mut a, "after revocation", None)?;
    ended(b)?;
    reject(&member, lobby, 401)?;
    let mut fresh = enter(&next, lobby)?;
    say(&mut fresh, "fresh", Some(&mut a))?;
    let rotated = other_call("auth.rotate", json!({"secret":initial["secret"]}), &next)?;
    ended(fresh)?;
    reject(&next, lobby, 401)?;
    let mut active = enter(&rotated, lobby)?;
    say(&mut a, "rotated", Some(&mut active))?;
    let id = &member["id"];
    sql(&format!(
        "UPDATE keldryon.lobby_members SET heartbeat_at=now()-interval '90 seconds' WHERE account_id={id}"
    ))?;
    active
        .socket
        .send(&Socket::frame(&json!({"op":"say","text":"expired"}))?)?;
    ended(active)?;
    reject(&rotated, lobby, 403)?;
    ensure!(
        call("lobby.current", json!({}), &rotated)? == json!({"lobby_id":null}),
        "Expired seat retained"
    );
    say(&mut a, "still seated", None)?;
    say(&mut c, "still separate", None)?;
    sql(&format!(
        "UPDATE keldryon.request_windows SET used=240 WHERE subject={id}"
    ))?;
    upgrade(remote, &rotated, lobby, 429, "", "/lobby")?;
    remote.call(
        "admin.access",
        json!({"id":other["id"],"disabled":true}),
        Some(admin),
        200,
    )?;
    ended(c)?;
    reject(&other, neighbor, 401)?;
    say(&mut a, "owner", None)?;
    let control = |q: &str| projects.sql("postgres", "bootstrap", q);
    control("ALTER DATABASE first ALLOW_CONNECTIONS false")?;
    let outage = (|| -> Result<()> {
        control("SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname='first'")?;
        a.socket
            .send(&Socket::frame(&json!({"op":"say","text":"offline"}))?)?;
        ended(a)?;
        reject(&owner, lobby, 503)?;
        broadcast(&mut guests, &room, 0)
    })();
    control("ALTER DATABASE first ALLOW_CONNECTIONS true")?;
    outage?;
    say(&mut enter(&owner, lobby)?, "reconnected", None)
}

pub fn lobby_room(root: &Path, args: &[String]) -> Result<()> {
    ensure!(args.is_empty(), "Usage: cargo xtask lobby-room");
    let cluster = Cluster::new()?;
    let projects = Projects::provision(root, &cluster)?;
    let mut env = projects.game("first", USER)?;
    let local = Game::start(&binary(root), &env)?;
    env.insert("KELDRYON_RATE_LIMITS".into(), "1".into());
    let remote = Game::start(&binary(root), &env)?;
    check(&local, &remote, &env["KELDRYON_ADMIN_TOKEN"], &projects)?;
    remote.stop()?;
    local.stop()?;
    drop(projects);
    cluster.close()?;
    println!(
        "Lobby room OK for membership, replacement, revocation, isolation, outage and recovery"
    );
    Ok(())
}
