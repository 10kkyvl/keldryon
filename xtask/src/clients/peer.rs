//! Client markers are ASCII lines. Never forward credentials or SDK diagnostics.
use super::*;
use std::{
    fs::File,
    io::Write,
    os::unix::fs::FileExt,
    process::Child,
    time::{Duration, Instant},
};
use tempfile::tempfile;

pub(super) struct Peer {
    pub(super) child: Child,
    pub(super) stdout: File,
    pub(super) stderr: File,
    offset: u64,
}

impl Peer {
    pub(super) fn spawn(cmd: &mut Command) -> Result<Self> {
        let stdout = tempfile()?;
        let stderr = tempfile()?;
        let child = cmd
            .stdin(Stdio::piped())
            .stdout(stdout.try_clone()?)
            .stderr(stderr.try_clone()?)
            .spawn()?;
        Ok(Self {
            child,
            stdout,
            stderr,
            offset: 0,
        })
    }

    pub(super) fn send(&mut self, input: &str) -> Result<()> {
        ensure!(
            input.is_ascii() && !input.contains(['\r', '\n']),
            "Invalid client command"
        );
        let pipe = self.child.stdin.as_mut().context("Missing client stdin")?;
        writeln!(pipe, "{input}")?;
        pipe.flush()?;
        Ok(())
    }

    pub(super) fn close_input(&mut self) {
        self.child.stdin.take();
    }

    pub(super) fn line(&mut self, limit: u64) -> Result<String> {
        let deadline = Instant::now() + Duration::from_secs(limit);
        let mut buf = [0u8; 512];
        loop {
            // Positional reads preserve the subprocess's independent write offset.
            let done = self.child.try_wait()?.is_some();
            let n = self.stdout.read_at(&mut buf, self.offset)?;
            if let Some(i) = buf[..n].iter().position(|c| *c == b'\n') {
                self.offset += i as u64 + 1;
                return Ok(std::str::from_utf8(&buf[..i])?.to_owned());
            }
            ensure!(n < buf.len(), "Oversized client marker");
            ensure!(!done, "Client exited before marker");
            ensure!(
                Instant::now() < deadline,
                "Timed out waiting for client marker"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    pub(super) fn expect(&mut self, text: &str, limit: u64) -> Result<()> {
        let line = self
            .line(limit)
            .with_context(|| format!("Awaiting {text}"))?;
        ensure!(line == text, "Unexpected client marker");
        Ok(())
    }

    pub(super) fn finish(mut self, seconds: u64) -> Result<()> {
        self.close_input();
        ensure!(
            crate::process::wait(&mut self.child, seconds)?.success()
                && self.stdout.metadata()?.len() == self.offset
                && self.stderr.metadata()?.len() == 0,
            "Unexpected client exit or output"
        );
        Ok(())
    }
}

impl Drop for Peer {
    fn drop(&mut self) {
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}
