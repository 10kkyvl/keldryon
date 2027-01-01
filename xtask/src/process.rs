//! Supervise short-lived local checks. Never print the child command or its environment.
use anyhow::{Context, Result, bail};
use std::{
    io::Read,
    process::{Child, Command, ExitStatus, Output, Stdio},
    thread,
    time::{Duration, Instant},
};

// PostgreSQL runs in a separate process group. Defer cancellation until
// owned children can be stopped and the private cluster directory removed.
static INTERRUPTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

extern "C" fn interrupted(_: libc::c_int) {
    INTERRUPTED.store(true, std::sync::atomic::Ordering::Relaxed);
}

pub fn handle_interrupts() -> Result<()> {
    static INSTALLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !INSTALLED.get_or_init(|| {
        [libc::SIGINT, libc::SIGTERM].into_iter().all(|sig| {
            // SAFETY: the handler has C signal ABI, static lifetime, and only stores a flag.
            unsafe {
                libc::signal(sig, interrupted as *const () as libc::sighandler_t) != libc::SIG_ERR
            }
        })
    }) {
        bail!("Cannot install cleanup handlers");
    }
    check_interrupt()
}
pub fn check_interrupt() -> Result<()> {
    if INTERRUPTED.load(std::sync::atomic::Ordering::Relaxed) {
        bail!("Test interrupted")
    }
    Ok(())
}

pub fn wait(child: &mut Child, seconds: u64) -> Result<ExitStatus> {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
            other => {
                let _ = child.kill();
                child.wait()?;
                other?;
                bail!("Child process timed out after {seconds}s")
            }
        }
    }
}

pub fn status(cmd: &mut Command, seconds: u64) -> Result<ExitStatus> {
    wait(&mut cmd.spawn()?, seconds)
}

fn drain(pipe: impl Read) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    // Keep draining after the bound to avoid blocking the child on a full pipe.
    let mut input = pipe.take(16 * 1024 * 1024 + 1);
    input.read_to_end(&mut bytes)?;
    if input.limit() == 0 {
        std::io::copy(&mut input.into_inner(), &mut std::io::sink())?;
        bail!("Unexpectedly large child output");
    }
    Ok(bytes)
}

pub fn output(cmd: &mut Command, seconds: u64) -> Result<Output> {
    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    thread::scope(|scope| {
        let out = child.stdout.take().context("Missing child stdout")?;
        let err = child.stderr.take().context("Missing child stderr")?;
        let stdout = scope.spawn(|| drain(out));
        let stderr = scope.spawn(|| drain(err));
        let status = wait(&mut child, seconds)?;
        let stdout = stdout
            .join()
            .map_err(|_| anyhow::anyhow!("Reading stdout failed"))??;
        let stderr = stderr
            .join()
            .map_err(|_| anyhow::anyhow!("Reading stderr failed"))??;
        Ok(Output {
            status,
            stdout,
            stderr,
        })
    })
}

#[cfg(unix)]
pub fn signal(child: &mut Child, sig: libc::c_int) -> Result<()> {
    if child.try_wait()?.is_none() {
        // SAFETY: the live, unreaped direct child retains this PID until wait().
        let rc = unsafe { libc::kill(child.id().try_into()?, sig) };
        if rc != 0 && child.try_wait()?.is_none() {
            return Err(std::io::Error::last_os_error().into());
        }
    }
    Ok(())
}
