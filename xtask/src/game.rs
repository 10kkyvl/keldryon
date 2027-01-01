//! Drive the real server through a private loopback listener and check the wire contract.
use crate::process::{output, signal, wait};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    env, fs,
    io::{Read, Write},
    net::{Ipv4Addr, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use tempfile::NamedTempFile;

// Enabled only by the combined live suite. Count operations after both wire checks.
type Coverage = std::sync::Mutex<std::collections::BTreeSet<String>>;
pub static COVERED: std::sync::OnceLock<Coverage> = std::sync::OnceLock::new();

pub type Env = BTreeMap<String, String>;

pub fn binary(root: &Path) -> PathBuf {
    let target = env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("target"));
    target.join("debug/keldryon")
}

pub fn migrate(binary: &Path, env: &Env) -> Result<()> {
    let result = output(
        Command::new(binary)
            .arg("migrate")
            .env_clear()
            .envs(env)
            .stdin(Stdio::null()),
        20,
    )?;
    ensure!(
        result.status.success() && result.stdout.trim_ascii() == br#"{"event":"migrated"}"#,
        "Migration failed"
    );
    Ok(())
}

fn matches(value: &Value, shape: &Value) -> bool {
    match shape {
        Value::Object(spec) => value.as_object().is_some_and(|obj| {
            obj.keys()
                .all(|k| spec.contains_key(k) || spec.contains_key(&format!("{k}?")))
                && spec.iter().all(|(key, t)| {
                    obj.get(key.trim_end_matches('?'))
                        .map_or_else(|| key.ends_with('?'), |v| matches(v, t))
                })
        }),
        Value::Array(spec) if spec.len() == 1 => value
            .as_array()
            .is_some_and(|a| a.iter().all(|v| matches(v, &spec[0]))),
        Value::String(kind) if kind.ends_with('?') && value.is_null() => true,
        Value::String(kind) => match kind.trim_end_matches('?') {
            "string" => value.is_string(),
            "number" => value.as_f64().is_some_and(|n| n.abs() < 9007199254740992.0),
            "boolean" => value.is_boolean(),
            "json" => true,
            _ => false,
        },
        _ => false,
    }
}

pub(crate) fn schema(root: &Path) -> Result<BTreeMap<String, Value>> {
    let mut ops = BTreeMap::new();
    for entry in fs::read_dir(root.join("api"))? {
        let path = entry?.path();
        if path.extension().is_some_and(|e| e == "json") {
            for (op, spec) in serde_json::from_slice::<BTreeMap<String, Value>>(&fs::read(path)?)? {
                ensure!(ops.insert(op, spec).is_none(), "Duplicate operation");
            }
        }
    }
    ensure!(!ops.is_empty(), "Missing API contracts");
    Ok(ops)
}

pub fn connect(port: u16) -> Result<TcpStream> {
    crate::process::check_interrupt()?;
    let limit = Duration::from_secs(6);
    let stream = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, port).into(), limit)?;
    stream.set_read_timeout(Some(limit))?;
    stream.set_write_timeout(Some(limit))?;
    Ok(stream)
}

pub fn http(port: u16, request: &[u8], expected: &[u16]) -> Result<(u16, Vec<u8>)> {
    let mut stream = connect(port)?;
    stream.write_all(request)?;
    let mut bytes = Vec::new();
    let mut read = stream.take(4 * 1024 * 1024);
    read.read_to_end(&mut bytes)?;
    ensure!(read.limit() > 0, "Oversized HTTP response");
    let n = bytes
        .windows(4)
        .position(|s| s == b"\r\n\r\n")
        .context("Truncated HTTP headers")?;
    let headers = std::str::from_utf8(&bytes[..n])?;
    let status = headers
        .split_whitespace()
        .nth(1)
        .context("Missing status")?
        .parse::<u16>()?;
    ensure!(
        expected.contains(&status),
        "Expected HTTP {expected:?}, got {status}"
    );
    ensure!(
        headers
            .lines()
            .any(|h| h.eq_ignore_ascii_case("cache-control: no-store")),
        "Missing Cache-Control"
    );
    let size = headers
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(key, _)| key.eq_ignore_ascii_case("content-length"))
        .context("Missing content length")?
        .1
        .trim()
        .parse::<usize>()?;
    ensure!(size == bytes.len() - n - 4, "Truncated response");
    Ok((status, bytes.split_off(n + 4)))
}

pub fn call_at(
    port: u16,
    op: &str,
    body: Value,
    token: Option<&str>,
    status: u16,
) -> Result<Value> {
    request(port, &schema(Path::new("."))?, op, body, token, &[status])
}
fn request(
    port: u16,
    ops: &BTreeMap<String, Value>,
    op: &str,
    body: Value,
    token: Option<&str>,
    expected: &[u16],
) -> Result<Value> {
    ensure!(!op.contains(['\n', '\r']), "Invalid operation");
    let bytes = serde_json::to_vec(&body)?;
    let mut request = format!(
        "POST /v1/rpc/{op} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n",
        bytes.len()
    );
    if let Some(token) = token {
        ensure!(!token.contains(['\n', '\r']), "Invalid token");
        request.push_str("Authorization: Bearer ");
        request.push_str(token);
        request.push_str("\r\n");
    }
    let mut request = request.into_bytes();
    request.extend_from_slice(b"\r\n");
    request.extend_from_slice(&bytes);
    let (status, data) =
        http(port, &request, expected).with_context(|| format!("RPC {op} failed"))?;
    let reply: Value = serde_json::from_slice(&data)?;
    if status == 200 {
        let spec = ops.get(op).context("Undocumented operation")?;
        ensure!(
            matches(&body, &spec["input"]) && matches(&reply, &spec["output"]),
            "Schema mismatch in {op}"
        );
        if let Some(covered) = COVERED.get() {
            covered
                .lock()
                .map_err(|_| anyhow::anyhow!("Missing coverage"))?
                .insert(op.into());
        }
    } else {
        ensure!(
            matches(&reply, &json!({"error":"string"})),
            "Invalid RPC error body"
        );
    }
    Ok(reply)
}

pub struct Game {
    child: Child,
    stdout: NamedTempFile,
    stderr: NamedTempFile,
    ops: BTreeMap<String, Value>,
    pub port: u16,
}

impl Game {
    pub fn pid(&self) -> u32 {
        self.child.id()
    }
    pub fn start(binary: &Path, env: &Env) -> Result<Self> {
        let ops = schema(Path::new("."))?;
        let stdout = NamedTempFile::new()?;
        let stderr = NamedTempFile::new()?;
        let child = Command::new(binary)
            .env_clear()
            .envs(env)
            .stdin(Stdio::null())
            .stdout(stdout.reopen()?)
            .stderr(stderr.reopen()?)
            .spawn()
            .context("Build the server first with cargo build --locked")?;
        let mut game = Self {
            child,
            stdout,
            stderr,
            ops,
            port: 0,
        };
        let start = Instant::now();
        loop {
            ensure!(
                game.child.try_wait()?.is_none(),
                "Local game server failed to start"
            );
            let mut data = Vec::new();
            game.stdout.reopen()?.take(1024).read_to_end(&mut data)?;
            if data.ends_with(b"\n") {
                let event: Value = serde_json::from_slice(&data)?;
                let port = event["port"].as_u64().context("Missing port")?.try_into()?;
                ensure!(
                    event == json!({"event":"ready","port":port}) && port != 0,
                    "Unexpected readiness event"
                );
                game.port = port;
                return Ok(game);
            }
            ensure!(
                start.elapsed() < Duration::from_secs(8),
                "Server readiness timed out"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    pub fn call(&self, op: &str, body: Value, token: Option<&str>, status: u16) -> Result<Value> {
        self.call_any(op, body, token, &[status])
    }

    pub fn call_any(
        &self,
        op: &str,
        body: Value,
        token: Option<&str>,
        expected: &[u16],
    ) -> Result<Value> {
        request(self.port, &self.ops, op, body, token, expected)
    }
    pub fn signal(&mut self, sig: i32) -> Result<()> {
        signal(&mut self.child, sig)
    }
    pub fn kill(mut self) -> Result<()> {
        self.child.kill()?;
        use std::os::unix::process::ExitStatusExt;
        let status = wait(&mut self.child, 5)?;
        ensure!(
            status.signal() == Some(libc::SIGKILL) && self.stderr.as_file().metadata()?.len() == 0,
            "Game should have been interrupted cleanly"
        );
        Ok(())
    }

    pub fn register(&self) -> Result<Value> {
        let mut nonce = [0u8; 8];
        getrandom::fill(&mut nonce).map_err(|_| anyhow::anyhow!("Missing entropy"))?;
        self.call(
            "auth.register",
            json!({"name":format!("test_{:016x}",u64::from_be_bytes(nonce))}),
            None,
            200,
        )
    }

    pub fn stop(mut self) -> Result<()> {
        ensure!(
            self.child.try_wait()?.is_none(),
            "Server stopped before shutdown"
        );
        signal(&mut self.child, libc::SIGTERM)?;
        ensure!(
            wait(&mut self.child, 6)?.success(),
            "Game server did not exit cleanly"
        );
        let stdout = fs::read(self.stdout.path())?;
        let end = stdout
            .iter()
            .position(|b| *b == b'\n')
            .context("Missing startup record")?;
        ensure!(
            &stdout[end + 1..] == b"{\"event\":\"stopped\"}\n"
                && self.stderr.as_file().metadata()?.len() == 0,
            "Unexpected output on game server shutdown"
        );
        Ok(())
    }
}
impl Drop for Game {
    fn drop(&mut self) {
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn optional_is_not_nullable() {
        let shape = json!({"a?":"number","list":["string?"]});
        assert!(matches(&json!({"list":[null,"a"]}), &shape));
        for bad in [
            json!({"list":[],"a":null}),
            json!({"list":[],"b":3}),
            json!({"list":[1]}),
            json!({"list":[],"a":9007199254740992u64}),
            json!({}),
        ] {
            assert!(!matches(&bad, &shape));
        }
    }
}
