//! Bounded subprocesses for offline signatures, tests and candidate probes.
use anyhow::{Result, ensure};
use std::io::{Read, Seek, Write};
use std::net::{SocketAddr, TcpStream};
use std::os::fd::AsRawFd;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            // Best effort on an earlier I/O failure or timeout. Always reap.
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

impl Running {
    fn spawn(command: &mut Command) -> Result<Self> {
        Ok(Self(
            command
                .stderr(Stdio::null())
                .stdout(Stdio::piped())
                .spawn()?,
        ))
    }

    fn read(&mut self, buf: &mut [u8], deadline: Instant) -> Result<usize> {
        let stdout = self
            .0
            .stdout
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("missing child output"))?;
        let mut poll = libc::pollfd {
            fd: stdout.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let ms = deadline
            .saturating_duration_since(Instant::now())
            .as_millis();
        // SAFETY: poll borrows a single descriptor, owned by the child handle.
        ensure!(
            ms > 0 && unsafe { libc::poll(&mut poll, 1, ms as i32) } > 0,
            "child output timeout"
        );
        Ok(stdout.read(buf)?)
    }

    fn finish(&mut self, deadline: Instant) -> Result<()> {
        while Instant::now() < deadline {
            if let Some(status) = self.0.try_wait()? {
                ensure!(status.success(), "child failed");
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        anyhow::bail!("child timed out")
    }

    fn output(&mut self, timeout: u64) -> Result<Vec<u8>> {
        let deadline = Instant::now() + Duration::from_secs(timeout);
        let mut bytes = Vec::new();
        let mut buf = [0; 4096];
        loop {
            let n = self.read(&mut buf, deadline)?;
            if n == 0 {
                break;
            }
            ensure!(bytes.len() + n <= 65536, "too much child output");
            bytes.extend_from_slice(&buf[..n]);
        }
        self.finish(deadline)?;
        Ok(bytes)
    }
}

pub(super) fn openssl(args: &[&str], files: &[&Path], input: &[u8]) -> Result<Vec<u8>> {
    let mut command = Command::new("/usr/bin/openssl");
    command.env_clear().args(args).args(files);
    // Only public input or a manifest is passed to OpenSSL. Test signing keys stay private.
    let mut data = tempfile::tempfile()?;
    data.write_all(input)?;
    data.rewind()?;
    Running::spawn(command.stdin(data))
        .and_then(|mut child| child.output(15))
        .map_err(|_| anyhow::anyhow!("OpenSSL verification or key operation failed"))
}

fn command(binary: &Path) -> Result<Command> {
    let mut command = Command::new(binary);
    command
        .current_dir(
            binary
                .parent()
                .ok_or_else(|| anyhow::anyhow!("invalid executable"))?,
        )
        .env_clear()
        .env("KELDRYON_HOST", "127.0.0.1")
        .env("KELDRYON_PORT", "0")
        .stdin(Stdio::null());
    Ok(command)
}

pub(super) fn ready(port: u16) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut stream = TcpStream::connect_timeout(
        &SocketAddr::from(([127, 0, 0, 1], port)),
        Duration::from_secs(3),
    )?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    stream.write_all(b"GET /readyz HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")?;
    let mut response = Vec::new();
    let mut chunk = [0; 1024];
    loop {
        stream.set_read_timeout(Some(deadline.saturating_duration_since(Instant::now())))?;
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        ensure!(response.len() + n <= 8192, "not ready");
        response.extend_from_slice(&chunk[..n]);
    }
    let message = std::str::from_utf8(&response)?;
    let (head, body) = message
        .split_once("\r\n\r\n")
        .ok_or_else(|| anyhow::anyhow!("not ready"))?;
    ensure!(
        head.starts_with("HTTP/1.1 200 ") && body == "ok\n",
        "not ready"
    );
    Ok(())
}

fn check(binary: &Path) -> Result<()> {
    let demo = Running::spawn(command(binary)?.arg("demo"))?.output(12)?;
    ensure!(
        demo.starts_with(b"OK guests=3 rooms=2 ")
            && demo.ends_with(b"remaining_tasks=0 remaining_rooms=0\n"),
        "demo failed"
    );
    let mut child = Running::spawn(&mut command(binary)?)?;
    let mut event = [0; 128];
    let n = child.read(&mut event, Instant::now() + Duration::from_secs(5))?;
    let digits = std::str::from_utf8(&event[..n])?
        .strip_prefix("{\"event\":\"ready\",\"port\":")
        .and_then(|s| s.strip_suffix("}\n"))
        .filter(|s| s.len() <= 5 && s.bytes().all(|b| b.is_ascii_digit()))
        .ok_or_else(|| anyhow::anyhow!("invalid startup event"))?;
    let port: u16 = digits.parse()?;
    ensure!(port > 0, "invalid startup event");
    ready(port)?;
    ensure!(child.0.try_wait()?.is_none(), "candidate exited early");
    // SAFETY: this PID belongs to our unreaped child and is never taken from the caller.
    ensure!(
        unsafe { libc::kill(child.0.id() as libc::pid_t, libc::SIGTERM) } == 0,
        "shutdown failed"
    );
    child.finish(Instant::now() + Duration::from_secs(5))
}

pub(super) fn probe(binary: &Path) -> Result<()> {
    check(binary).map_err(|_| anyhow::anyhow!("candidate probe failed"))
}
