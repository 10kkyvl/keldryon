//! Standalone Linux controller for the opt-in two-host drill. Build with rustc.
//! Only this controller's direct child may be paused, resumed or terminated.
use std::{
    env,
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::process::CommandExt,
    process::{Child, Command, ExitCode, Stdio},
    thread,
    time::{Duration, Instant},
};

#[cfg(not(all(
    target_os = "linux",
    any(target_arch = "aarch64", target_arch = "x86_64")
)))]
compile_error!("Build the controller for the Linux x86-64 or AArch64 worker");

// Linux UAPI constants for the supported 64-bit worker targets.
const STOP: i32 = 19;
const CONT: i32 = 18;
const TERM: i32 = 15;
const KILL: i32 = 9;
const WUNTRACED: i32 = 2;
const CPU: i32 = 0;
const CORE: i32 = 4;
const ADDRESS_SPACE: i32 = 9;
const PARENT_DEATH_SIGNAL: i32 = 1;

#[repr(C)]
struct PollFd {
    fd: i32,
    events: i16,
    revents: i16,
}

unsafe extern "C" {
    fn kill(pid: i32, signal: i32) -> i32;
    fn nice(delta: i32) -> i32;
    fn setrlimit(resource: i32, limits: *const [u64; 2]) -> i32;
    fn waitpid(pid: i32, status: *mut i32, flags: i32) -> i32;
    fn poll(fds: *mut PollFd, count: usize, timeout: i32) -> i32;
    fn prctl(option: i32, ...) -> i32;
    fn getppid() -> i32;
}

fn bad() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn limits(parent: i32) -> io::Result<()> {
    // SAFETY: runs in the freshly forked child. Use only process-local syscalls
    // and stack values. The parent check closes the race before prctl.
    unsafe {
        if prctl(PARENT_DEATH_SIGNAL, KILL as usize, 0usize, 0usize, 0usize) < 0
            || getppid() != parent
        {
            return Err(bad());
        }
        for (resource, limit) in [(ADDRESS_SPACE, 256u64 << 20), (CPU, 20), (CORE, 0)] {
            if setrlimit(resource, &[limit, limit]) != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        if nice(10) < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

fn command_line(input: &mut impl BufRead) -> io::Result<String> {
    let mut fd = PollFd {
        fd: 0,
        events: 1,
        revents: 0,
    };
    // SAFETY: fd is a writable single-entry array for the duration of poll.
    let ready = unsafe { poll(&mut fd, 1, 30_000) };
    if ready <= 0 {
        return Err(io::ErrorKind::TimedOut.into());
    }
    let mut line = String::new();
    input.take(128).read_line(&mut line)?;
    if line.is_empty() {
        return Ok("close".into());
    }
    line.strip_suffix('\n').map(str::to_owned).ok_or_else(bad)
}

fn reply(line: &str) -> io::Result<()> {
    let mut out = io::stdout().lock();
    writeln!(out, "{line}")?;
    out.flush()
}

struct Worker(Child);

impl Worker {
    fn signal(&self, sig: i32) -> io::Result<()> {
        // SAFETY: this controller exclusively owns this unreaped child.
        if unsafe { kill(self.0.id() as i32, sig) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    fn pause(&mut self) -> io::Result<()> {
        self.signal(STOP)?;
        let mut status = 0;
        let pid = self.0.id() as i32;
        // SAFETY: wait for this child only with a stack-allocated status slot.
        if unsafe { waitpid(pid, &mut status, WUNTRACED) } != pid
            || status & 0xff != 0x7f
            || (status >> 8) & 0xff != STOP
        {
            return Err(bad());
        }
        Ok(())
    }
    fn stop(&mut self) -> io::Result<()> {
        if self.0.try_wait()?.is_none() {
            self.signal(CONT)?;
            self.signal(TERM)?;
            let limit = Instant::now() + Duration::from_secs(5);
            while self.0.try_wait()?.is_none() {
                if Instant::now() >= limit {
                    self.0.kill()?;
                    self.0.wait()?;
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
        }
        Ok(())
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

fn run() -> io::Result<()> {
    let cwd = env::current_dir()?;
    let dir = cwd.to_str().ok_or_else(bad)?;
    let suffix = dir.strip_prefix("/tmp/keldryon.").ok_or_else(bad)?;
    if suffix.len() != 12 || !suffix.bytes().all(|c| c.is_ascii_alphanumeric()) {
        return Err(bad());
    }
    let mut input = io::stdin().lock();
    let secret = command_line(&mut input)?;
    if secret.len() != 64 || !secret.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(bad());
    }
    let url = format!(
        "host={dir} port=5432 dbname=first user=keldryon password={secret} sslmode=disable"
    );
    let mut cmd = Command::new("./game");
    cmd.env_clear()
        .env("KELDRYON_DATABASE_URL", url)
        .env("KELDRYON_HOST", "127.0.0.1")
        .env("KELDRYON_PORT", "0")
        .env("KELDRYON_ARENA_RESUME", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let parent = std::process::id() as i32;
    // SAFETY: limits() performs no allocation or I/O with the Rust runtime.
    unsafe {
        cmd.pre_exec(move || limits(parent));
    }
    let mut game = Worker(cmd.spawn()?);
    let mut event = String::new();
    let out = game.0.stdout.as_mut().ok_or_else(bad)?;
    BufReader::new(out.take(256)).read_line(&mut event)?;
    let port = event
        .strip_prefix("{\"event\":\"ready\",\"port\":")
        .and_then(|s| s.strip_suffix("}\n"))
        .and_then(|value| value.parse::<u16>().ok())
        .filter(|&p| p != 0)
        .ok_or_else(bad)?;
    reply(&port.to_string())?;
    // One request per acknowledgement. No additional process or remote command
    // can be selected from input.
    loop {
        let line = command_line(&mut input);
        match line.as_deref() {
            Ok("stop") => {
                game.pause()?;
                reply("stop")?;
            }
            Ok("resume") => {
                game.signal(CONT)?;
                reply("resume")?;
            }
            Ok("close") => break,
            _ => {
                game.stop()?;
                return Err(bad());
            }
        }
    }
    game.stop()?;
    reply("closed")
}

fn main() -> ExitCode {
    if run().is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
