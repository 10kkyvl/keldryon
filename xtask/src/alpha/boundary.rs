//! Validate HTTP response policy, static console bytes and the login window.
use super::*;
use std::io::{Read, Write};

fn exchange(
    g: &Game,
    key: &str,
    path: &str,
    expected: u16,
    pairs: &[(&str, &str)],
    body: Option<&[u8]>,
) -> Result<Vec<u8>> {
    let socket = game::connect(g.port)?;
    let mut request = Vec::new();
    let method = if body.is_some() { "POST" } else { "GET" };
    write!(request, "{method} {path} HTTP/1.1\r\nConnection: close\r\n")?;
    if !pairs.iter().any(|(k, _)| *k == "Host") {
        write!(request, "Host: 127.0.0.1:{}\r\n", g.port)?
    }
    for (k, v) in pairs {
        write!(request, "{k}: {v}\r\n")?
    }
    if let Some(data) = body {
        write!(request, "Content-Length: {}\r\n\r\n", data.len())?;
        request.extend_from_slice(data);
    } else {
        request.extend_from_slice(b"\r\n")
    }
    use std::io::BufRead;
    let mut stream = std::io::BufReader::new(socket);
    stream.get_mut().write_all(&request)?;
    // Early HTTP rejections may close the connection immediately after
    // Content-Length bytes. Read the framed reply without waiting for EOF.
    let mut data = Vec::new();
    while !data.ends_with(b"\r\n\r\n") {
        let n = stream.by_ref().take(16384).read_until(b'\n', &mut data)?;
        ensure!(n > 0 && data.len() <= 16384, "Incomplete HTTP headers");
    }
    let mut fields = [httparse::EMPTY_HEADER; 64];
    let mut reply = httparse::Response::new(&mut fields);
    let httparse::Status::Complete(idx) = reply.parse(&data)? else {
        bail!("Missing HTTP headers")
    };
    ensure!(
        reply.code == Some(expected),
        "HTTP status {:?} expected {expected}",
        reply.code
    );
    let header = |name: &str| {
        reply
            .headers
            .iter()
            .find(|h| h.name.eq_ignore_ascii_case(name))
            .map(|h| h.value)
    };
    ensure!(
        header("cache-control") == Some(b"no-store")
            && header("x-content-type-options") == Some(b"nosniff")
            && header("access-control-allow-origin").is_none(),
        "Unexpected HTTP policy"
    );
    if expected == 200 && path.starts_with("/console/") {
        ensure!(
            header("content-security-policy").is_some_and(
                |value| String::from_utf8_lossy(value).contains("frame-ancestors 'none'")
            ) && header("referrer-policy") == Some(b"no-referrer")
        );
    }
    ensure!(idx == data.len(), "Invalid HTTP response header");
    let length =
        std::str::from_utf8(header("content-length").context("Missing HTTP content length")?)?
            .parse::<usize>()?;
    ensure!(length <= 1024 * 1024, "Response too large");
    let mut payload = vec![0; length];
    stream.read_exact(&mut payload)?;
    ensure!(
        !String::from_utf8_lossy(&payload).contains(key),
        "Private credential in reply"
    );
    Ok(payload)
}
pub(super) fn run(root: &Path, s: &Suite, g: &Game) -> Result<()> {
    let key = s.admin.as_str();
    for name in ["/healthz", "/readyz"] {
        ensure!(exchange(g, key, name, 200, &[], None)? == b"ok\n");
    }
    for (file, marker) in [
        ("", "<html"),
        ("index.html", "<html"),
        ("app.js", "admin."),
        ("style.css", "{"),
    ] {
        let bytes = exchange(g, key, &format!("/console/{file}"), 200, &[], None)?;
        let disk = root
            .join("console")
            .join(if file.is_empty() { "index.html" } else { file });
        ensure!(
            std::str::from_utf8(&bytes)?.contains(marker) && bytes == fs::read(disk)?,
            "Rebuild after console changes"
        );
    }
    for path in ["/console/index.html?ignored", "/console/private"] {
        exchange(g, key, path, 404, &[], None)?;
    }
    let host = ("Host", "foreign.invalid");
    exchange(g, key, "/console/", 404, &[host], None)?;
    let admin = "/v1/rpc/admin.overview";
    let auth = ("Authorization", format!("Bearer {key}"));
    let auth = (auth.0, auth.1.as_str());
    let mime = ("Content-Type", "application/json");
    let post = |code, headers: &[(&str, &str)], bytes: &[u8]| {
        exchange(g, key, admin, code, headers, Some(bytes))
    };
    post(415, &[auth], b"{}")?;
    post(400, &[auth, mime, mime], b"{}")?;
    post(400, &[auth, auth, mime], b"{}")?;
    post(403, &[auth, mime, host], b"{}")?;
    post(
        403,
        &[auth, mime, ("Origin", "http://foreign.invalid")],
        b"{}",
    )?;
    post(
        200,
        &[
            auth,
            mime,
            ("Origin", &format!("http://127.0.0.1:{}", g.port)),
        ],
        b"{}",
    )?;
    let allowed = [auth, mime];
    exchange(
        g,
        key,
        &format!("{admin}?ignored"),
        400,
        &allowed,
        Some(b"{}"),
    )?;
    for body in ["{", "null", "[]", r#"{"id":1}"#] {
        post(400, &allowed, body.as_bytes())?;
    }
    let mut bytes = b"{}".to_vec();
    bytes.resize(16384, b' ');
    post(200, &allowed, &bytes)?;
    bytes.push(b' ');
    ensure!(
        serde_json::from_slice::<Value>(&post(413, &allowed, &bytes)?)?
            == json!({"error":"too_large"})
    );
    let player = g.register()?;
    let mut throttled = false;
    for _ in 0..121 {
        if g.call_any("auth.register", json!({"name":"!"}), None, &[400, 429])?["error"]
            == "rate_limited"
        {
            throttled = true;
            break;
        }
    }
    ensure!(throttled, "Registration failed to throttle");
    for op in ["auth.login", "auth.login_external"] {
        ensure!(g.call(op, json!({}), None, 429)? == json!({"error":"rate_limited"}));
    }
    ensure!(rpc(g, "auth.me", json!({}), token(&player)?)?["id"] == player["id"]);
    rpc(g, "admin.overview", json!({}), key)?;
    println!("Console assets, RPC boundaries and shared auth rate limit OK");
    Ok(())
}
pub(super) fn outage(s: &Suite, g: &Game, t: &str) -> Result<()> {
    let sql = |stmt| s.db.sql("postgres", stmt);
    let probe = |path, status| exchange(g, &s.admin, path, status, &[], None);
    sql("ALTER DATABASE alpha ALLOW_CONNECTIONS false")?;
    let result = (|| -> Result<()> {
        sql(
            "SELECT pg_terminate_backend(pid, 2000) FROM pg_stat_activity WHERE datname = 'alpha' AND backend_type = 'client backend'",
        )?;
        probe("/readyz", 503)?;
        ensure!(deny(g, "auth.me", json!({}), t, 503)? == json!({"error":"unavailable"}));
        probe("/healthz", 200)?;
        Ok(())
    })();
    sql("ALTER DATABASE alpha ALLOW_CONNECTIONS true")?;
    result?;
    probe("/readyz", 200)?;
    rpc(g, "auth.me", json!({}), t)?;
    println!("Database outage, liveness, readiness and reconnection OK");
    Ok(())
}
