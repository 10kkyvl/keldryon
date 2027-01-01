//! Optional two-machine drill. Only an explicitly named, preconfigured SSH
//! test host receives the worker and its controller. No implicit remote target.
use super::{
    ROLE,
    arena_rejoin::{Local, Match},
    competition::get,
    pg_link::{Link, MATCH_UPDATE, SOCKET, private_link},
};
use crate::{
    game::{self, Game},
    pg::Cluster,
    process::{output, signal, wait},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    os::fd::AsRawFd,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const LIMIT: Duration = Duration::from_secs(5);
const USAGE: &str =
    "Usage: cargo xtask two-hosts --host ALIAS --binary PATH [--controller PATH] [--arena]";

struct Options {
    alias: String,
    binary: PathBuf,
    controller: PathBuf,
    arena: bool,
}

impl Options {
    fn parse(args: &[String]) -> Result<Self> {
        let (mut host, mut binary, mut controller, mut arena) = (None, None, None, false);
        let mut iter = args.iter();
        while let Some(arg) = iter.next() {
            match arg.as_str() {
                "--host" if host.is_none() => host = Some(iter.next().context(USAGE)?.clone()),
                "--binary" if binary.is_none() => {
                    binary = Some(PathBuf::from(iter.next().context(USAGE)?))
                }
                "--controller" if controller.is_none() => {
                    controller = Some(PathBuf::from(iter.next().context(USAGE)?))
                }
                "--arena" if !arena => arena = true,
                _ => bail!(USAGE),
            }
        }
        let alias = host.context(USAGE)?;
        ensure!(
            (1..=101).contains(&alias.len())
                && alias.as_bytes()[0].is_ascii_alphanumeric()
                && alias
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c)),
            "Use an SSH config alias"
        );
        let binary = binary.context(USAGE)?;
        let controller = controller.unwrap_or_else(|| binary.with_file_name("controller"));
        Ok(Self {
            alias,
            binary,
            controller,
            arena,
        })
    }
}

fn ssh() -> Command {
    let mut cmd = Command::new("ssh");
    cmd.args([
        "-T",
        "-oBatchMode=yes",
        "-oStrictHostKeyChecking=yes",
        "-oConnectTimeout=7",
        "-oExitOnForwardFailure=yes",
        "-oLogLevel=ERROR",
        "-oForwardAgent=no",
        "-oForwardX11=no",
        "-S",
        "none",
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null());
    cmd
}

fn execute(alias: &str, script: &str, file: Option<&Path>) -> Result<String> {
    let mut command = ssh();
    command.args([alias, script]);
    if let Some(path) = file {
        command.stdin(File::open(path).context("Could not read worker binary")?);
    }
    let reply = output(&mut command, 45)?;
    ensure!(reply.status.success(), "SSH fixture command failed");
    Ok(String::from_utf8(reply.stdout)?.trim().to_owned())
}

fn directory_valid(dir: &str) -> bool {
    dir.strip_prefix("/tmp/keldryon.")
        .is_some_and(|s| s.len() == 12 && s.bytes().all(|b| b.is_ascii_alphanumeric()))
}

struct Forward(Child);
impl Drop for Forward {
    fn drop(&mut self) {
        let _ = signal(&mut self.0, libc::SIGTERM);
        let _ = wait(&mut self.0, 5);
    }
}
impl Forward {
    fn open(alias: &str, remote: u16) -> Result<(Self, u16)> {
        let local = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?
            .local_addr()?
            .port();
        let child = ssh()
            .args([
                "-N",
                "-L",
                &format!("127.0.0.1:{local}:127.0.0.1:{remote}"),
                alias,
            ])
            .spawn()?;
        let mut bridge = Self(child);
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            ensure!(
                bridge.0.try_wait()?.is_none() && Instant::now() < end,
                "Forwarding failed"
            );
            if TcpStream::connect_timeout(
                &(Ipv4Addr::LOCALHOST, local).into(),
                Duration::from_millis(100),
            )
            .is_ok()
            {
                return Ok((bridge, local));
            }
            thread::sleep(Duration::from_millis(50));
        }
    }
}

struct Session(Child);
impl Drop for Session {
    fn drop(&mut self) {
        self.0.stdin.take();
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = wait(&mut self.0, 8);
        }
    }
}
impl Session {
    fn exchange(&mut self, line: &str) -> Result<String> {
        let input = self.0.stdin.as_mut().context("Controller input closed")?;
        writeln!(input, "{line}")?;
        input.flush()?;
        let output = self.0.stdout.as_mut().context("Controller output closed")?;
        let mut message = Vec::new();
        let end = Instant::now() + Duration::from_secs(12);
        loop {
            let mut fd = libc::pollfd {
                fd: output.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            let timeout = end.saturating_duration_since(Instant::now()).as_millis() as i32;
            // SAFETY: stdout and the single pollfd live through this call.
            let ready = unsafe { libc::poll(&mut fd, 1, timeout) };
            ensure!(ready > 0 && message.len() < 64, "Controller did not answer");
            let mut byte = [0u8; 1];
            output.read_exact(&mut byte)?;
            if byte[0] == b'\n' {
                break;
            }
            message.push(byte[0]);
        }
        Ok(String::from_utf8(message)?)
    }
}

trait Control {
    fn port(&self) -> u16;
    fn command(&mut self, line: &str) -> Result<()>;
}
struct Remote<'a> {
    port: u16,
    session: &'a mut Session,
}
impl Control for Remote<'_> {
    fn port(&self) -> u16 {
        self.port
    }
    fn command(&mut self, line: &str) -> Result<()> {
        ensure!(
            self.session.exchange(line)? == line,
            "Unexpected controller state"
        );
        Ok(())
    }
}

fn experiment(
    owner: &mut impl Control,
    peer: &Game,
    link: &Link,
    db: &Local<'_>,
    cut: bool,
) -> Result<()> {
    let port = owner.port();
    let call = |op, body, t: &str, status| game::call_at(port, op, body, Some(t), status);
    let m = Match::new(peer, "sparks")?;
    let [a, b] = &m.tokens;
    let route = || get(peer, "match.route", m.key(), b);
    let limit = Instant::now() + LIMIT;
    while !route()?["owner"].is_null() {
        ensure!(Instant::now() < limit, "Initial lease did not expire");
        thread::sleep(Duration::from_millis(50));
    }
    let before = Instant::now();
    let saved = call(
        "match.move",
        json!({"match_id":m.id,"version":0,"take":3}),
        a,
        200,
    )?;
    let latency = before.elapsed();
    ensure!(saved["version"] == 1 && saved["remaining"] == 9);
    let prior = route()?;
    ensure!(!prior["owner"].is_null() && prior["node"] != prior["owner"]);
    let write = json!({"match_id":m.id,"version":1,"take":2});
    let mut start = Instant::now();
    if cut {
        link.arm("before_update")?;
        ensure!(call("match.move", write.clone(), b, 503)? == json!({"error":"unavailable"}));
        start = link.cut_at().context("Missing link cut")?;
    } else {
        owner.command("stop")?;
    }
    let takeover = (|| -> Result<Duration> {
        ensure!(
            get(peer, "match.get", m.key(), a)? == saved,
            "Acknowledgement lost"
        );
        ensure!(
            peer.call("match.move", write.clone(), Some(b), 409)? == json!({"error":"not_owner"})
        );
        while !route()?["owner"].is_null() {
            ensure!(start.elapsed() < LIMIT, "Lease did not expire");
            thread::sleep(Duration::from_millis(25));
        }
        ensure!(get(peer, "match.get", m.key(), b)? == saved);
        let second = get(peer, "match.move", write, b)?;
        let delay = start.elapsed();
        ensure!(second["version"] == 2 && second["remaining"] == 7);
        let next = route()?;
        ensure!(
            next["owner"] == next["node"]
                && next["epoch"] == prior["epoch"].as_u64().context("Missing epoch")? + 1
        );
        Ok(delay)
    })();
    if cut {
        link.reconnect();
    } else {
        owner.command("resume")?;
    }
    let delay = takeover?;
    ensure!(
        call(
            "match.move",
            json!({"match_id":m.id,"version":2,"take":3}),
            a,
            409
        )? == json!({"error":"not_owner"})
    );
    let mut last = Value::Null;
    let mut result = Value::Null;
    for (v, take) in (2usize..).zip([3, 2, 1, 1]) {
        last = json!({"match_id":m.id,"version":v,"take":take});
        result = get(peer, "match.move", last.clone(), &m.tokens[v % 2])?;
    }
    ensure!(result["state"] == "finished" && result["winner_id"] == saved["second_id"]);
    ensure!(peer.call("match.move", last, Some(b), 409)? == json!({"error":"conflict"}));
    ensure!(call("match.get", m.key(), a, 200)? == result);
    ensure!(get(peer, "wallet.get", json!({}), a)?["coins"] == 0);
    ensure!(get(peer, "wallet.get", json!({}), b)?["coins"] == 10);
    ensure!(
        db.sql(&format!(
            "SELECT count(*),sum(coins),sum(points) FROM keldryon.wallet_ledger WHERE match_id={}",
            m.id
        ))? == "1|10|1"
    );
    println!(
        "{} write_ms={:.1} recovery_ms={:.1} lost=0 awards=1",
        if cut { "database" } else { "worker" },
        latency.as_secs_f64() * 1000.,
        delay.as_secs_f64() * 1000.
    );
    ensure!(delay < LIMIT, "Recovery exceeded five seconds");
    Ok(())
}

fn arena(owner: &mut impl Control, peer: &Game, db: &Local<'_>) -> Result<()> {
    let m = Match::new(peer, "arena")?;
    m.no_owner(peer, 0)?;
    let before = Instant::now();
    let (mut a, mut b, first) = m.pair(owner.port())?;
    a.send(1, true)?;
    a.state(json!({"accepted":[1,0]}))?;
    b.state(json!({"accepted":[1,0]}))?;
    let setup = before.elapsed();
    let before = Instant::now();
    owner.command("stop")?;
    let result = (|| -> Result<_> {
        m.no_owner(peer, 0)?;
        let mut left = m.seat(peer.port, 0)?;
        let resumed = left.state(json!({"ready":false,"accepted":[1,0]}))?;
        ensure!(
            resumed["epoch"].as_u64().context("Missing new epoch")?
                > first["epoch"].as_u64().context("Missing epoch")?
        );
        let mut right = m.seat(peer.port, 1)?;
        right.state(json!({"ready":true,"accepted":[1,0]}))?;
        left.state(json!({"ready":true}))?;
        right.send(1, true)?;
        right.state(json!({"accepted":[1,1]}))?;
        left.state(json!({"accepted":[1,1]}))?;
        Ok((left, right, before.elapsed()))
    })();
    owner.command("resume")?;
    let (mut left, right, delay) = result?;
    left.send(2, false)?;
    left.state(json!({"accepted":[2,1]}))?;
    m.settle(left, right, peer, db)?;
    println!(
        "Arena seats_and_first_move_ms={:.1} recovery_ms={:.1} lost=0 awards=1",
        setup.as_secs_f64() * 1000.,
        delay.as_secs_f64() * 1000.
    );
    ensure!(delay < LIMIT, "Arena recovery exceeded five seconds");
    Ok(())
}

fn run(opts: &Options, dir: &str, cluster: &Cluster, db: &Local<'_>) -> Result<()> {
    let alias = &opts.alias;
    for (name, path) in [("game", &opts.binary), ("controller", &opts.controller)] {
        execute(
            alias,
            &format!("cd {dir} && umask 077 && cat > {name} && chmod 700 {name}"),
            Some(path),
        )?;
    }
    let link = private_link(cluster, MATCH_UPDATE)?;
    let peer = db.start()?;
    let remote = ssh()
        .args([
            "-R",
            &format!("{dir}/{SOCKET}:{}/{SOCKET}", link.path().display()),
            alias,
            &format!("cd {dir} && exec timeout -k 6 120 ./controller"),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut session = Session(remote);
    // Only the login generated for this disposable project may cross the link.
    let prefix = format!("{} password=", cluster.url("first", ROLE));
    let generated = db.env["KELDRYON_DATABASE_URL"]
        .strip_prefix(&prefix)
        .context("Expected disposable database")?;
    ensure!(
        generated.len() == 64 && generated.bytes().all(|c| c.is_ascii_hexdigit()),
        "Expected disposable login"
    );
    let remote = session
        .exchange(generated)?
        .parse::<u16>()
        .context("Invalid remote port")?;
    ensure!(remote != 0, "Invalid remote port");
    let (bridge, port) = Forward::open(alias, remote)?;
    let mut owner = Remote {
        port,
        session: &mut session,
    };
    for cut in [false, true] {
        experiment(&mut owner, &peer, &link, db, cut)?;
    }
    if opts.arena {
        arena(&mut owner, &peer, db)?;
    }
    drop(bridge);
    ensure!(
        session.exchange("close")? == "closed",
        "Controller did not stop"
    );
    ensure!(wait(&mut session.0, 8)?.success(), "Controller failed");
    peer.stop()?;
    link.close()
}

pub fn two_hosts(root: &Path, args: &[String]) -> Result<()> {
    let opts = Options::parse(args)?;
    ensure!(
        opts.binary.is_file() && opts.controller.is_file() && game::binary(root).is_file(),
        "Build both game executables and the Linux controller first"
    );
    ensure!(
        opts.binary.canonicalize()? != opts.controller.canonicalize()?,
        "Select a separate controller"
    );
    let cluster = Cluster::new()?;
    let mut db = Local::new(root, &cluster)?;
    db.env.insert("KELDRYON_ARENA_RESUME".into(), "1".into());
    let dir = execute(
        &opts.alias,
        "umask 077; mktemp -d /tmp/keldryon.XXXXXXXXXXXX",
        None,
    )?;
    ensure!(directory_valid(&dir), "Unexpected fixture path");
    let result = run(&opts, &dir, &cluster, &db);
    let cleanup = execute(
        &opts.alias,
        &format!("cd {dir} && rm -f game controller {SOCKET} && cd / && rmdir {dir}"),
        None,
    );
    drop(db);
    cluster.close()?;
    cleanup.context(
        "Remote fixture cleanup failed. Check the private test directory after its timeout.",
    )?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_host_and_private_directory() {
        assert!(Options::parse(&[]).is_err());
        for alias in ["-p22", "user@host", "test;exit", "name with spaces", ""] {
            assert!(
                Options::parse(&[
                    "--host".into(),
                    alias.into(),
                    "--binary".into(),
                    "worker".into()
                ])
                .is_err()
            );
        }
        let options = Options::parse(&[
            "--host".into(),
            "test-only".into(),
            "--binary".into(),
            "work/worker".into(),
            "--arena".into(),
        ])
        .unwrap();
        assert!(options.arena && options.controller == Path::new("work/controller"));
        assert!(directory_valid("/tmp/keldryon.aB1C2D3E4F56"));
        for bad in [
            "/tmp/keldryon.",
            "/tmp/keldryon.123456789012/",
            "/tmp/keldryon.12345678901;",
            "/tmp/other.123456789012",
        ] {
            assert!(!directory_valid(bad));
        }
    }

    struct Loopback(Game);
    impl Control for Loopback {
        fn port(&self) -> u16 {
            self.0.port
        }
        fn command(&mut self, line: &str) -> Result<()> {
            match line {
                "stop" => crate::database::arena_rejoin::pause(&mut self.0, Instant::now() + LIMIT),
                "resume" => self.0.signal(libc::SIGCONT),
                _ => bail!("Invalid test control"),
            }
        }
    }
    #[test]
    #[ignore = "requires a debug build and PostgreSQL 16, uses only loopback"]
    fn local_transfer() -> Result<()> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .context("Missing source root")?;
        std::env::set_current_dir(root)?;
        let cluster = Cluster::new()?;
        let mut db = Local::new(root, &cluster)?;
        db.env.insert("KELDRYON_ARENA_RESUME".into(), "1".into());
        let peer = db.start()?;
        let link = private_link(&cluster, MATCH_UPDATE)?;
        let mut env = db.env.clone();
        let old = cluster.url("first", ROLE);
        env.insert(
            "KELDRYON_DATABASE_URL".into(),
            format!(
                "{} sslmode=disable",
                db.env["KELDRYON_DATABASE_URL"].replacen(&old, &link.url("first", ROLE), 1)
            ),
        );
        let mut owner = Loopback(Game::start(&db.binary, &env)?);
        for cut in [false, true] {
            experiment(&mut owner, &peer, &link, &db, cut)?;
        }
        arena(&mut owner, &peer, &db)?;
        owner.0.stop()?;
        peer.stop()?;
        link.close()?;
        drop(db);
        cluster.close()
    }
}
