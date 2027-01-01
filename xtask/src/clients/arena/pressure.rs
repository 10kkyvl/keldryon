//! Isolated, bounded helper in a fresh subprocess with an empty environment.
use super::{drill::Race, *};
use std::{
    io::{BufRead, Read, Write},
    os::unix::fs::FileExt,
    time::Instant,
};

const MEMORY_KIB: u64 = 48 * 1024;
const PROBE: &[u8] = b"probe\n";

pub(super) fn fixture() -> Result<()> {
    ensure!(
        !env::vars_os().any(|(key, _)| key.to_string_lossy().starts_with("KELDRYON_")),
        "Fixture inherited game settings"
    );
    let core = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    let cpu = libc::rlimit {
        rlim_cur: 1,
        rlim_max: 1,
    };
    let mut observed = core;
    // SAFETY: limits apply to this child only. All pointers reference initialized structures.
    let ok = unsafe {
        libc::setrlimit(libc::RLIMIT_CORE, &core) == 0
            && libc::setrlimit(libc::RLIMIT_CPU, &cpu) == 0
            && libc::getrlimit(libc::RLIMIT_CPU, &mut observed) == 0
    };
    ensure!(
        ok && observed.rlim_cur == 1 && observed.rlim_max == 1,
        "CPU limits unavailable"
    );
    let mut input = std::io::stdin().lock();
    let mut out = std::io::stdout().lock();
    let mut marker = |bytes: &[u8]| -> Result<()> {
        out.write_all(bytes)?;
        out.flush()?;
        Ok(())
    };
    marker(b"R")?;
    let mut line = Vec::new();
    input.by_ref().take(65).read_until(b'\n', &mut line)?;
    if line.len() > 64 {
        std::process::exit(10);
    }
    match line.as_slice() {
        PROBE => return Ok(()),
        b"memory\n" => {
            // Touch every page and retain the allocation until the supervisor intervenes.
            let pages = vec![0xa5u8; 64 * 1024 * 1024];
            std::hint::black_box(&pages);
            marker(b"A")?;
            input.read_exact(&mut [0u8])?;
            std::hint::black_box(pages);
        }
        b"time\n" => {
            marker(b"A")?;
            let deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < deadline {
                std::hint::spin_loop();
            }
        }
        b"output\n" => {
            let mut message = [b'x'; 64];
            message[0] = b'A';
            marker(&message)?;
            input.read_exact(&mut [0u8])?;
        }
        _ => bail!("Unknown fixture input"),
    }
    bail!("Fixture outlived the supervisor")
}

fn resident(pid: u32) -> Result<u64> {
    let stats = success(
        Command::new("/bin/ps")
            .env_clear()
            .args(["-o", "rss=", "-p", &pid.to_string()]),
        1,
    )?;
    Ok(std::str::from_utf8(&stats.stdout)?.trim().parse()?)
}

fn byte(peer: &mut Peer, offset: u64, limit: Duration) -> Result<Option<u8>> {
    let start = Instant::now();
    let mut byte = [0u8];
    loop {
        let exited = peer.child.try_wait()?.is_some();
        if peer.stdout.read_at(&mut byte, offset)? == 1 {
            return Ok(Some(byte[0]));
        }
        if exited || start.elapsed() >= limit {
            return Ok(None);
        }
        thread::sleep(Duration::from_millis(1));
    }
}

fn pressure(command: &[u8], mut advance: impl FnMut() -> Result<Value>) -> Result<&'static str> {
    let mut child = Peer::spawn(
        Command::new(env::current_exe()?)
            .env_clear()
            .args(["arena", "--fixture"]),
    )?;
    ensure!(
        byte(&mut child, 0, Duration::from_secs(2))? == Some(b'R'),
        "Fixture did not start"
    );
    let baseline = resident(child.child.id())?;
    ensure!(
        (1..MEMORY_KIB).contains(&baseline),
        "Fixture baseline RSS exceeds limit"
    );
    let start = Instant::now();
    child
        .child
        .stdin
        .as_mut()
        .context("Fixture input missing")?
        .write_all(command)?;
    if command == PROBE {
        child.close_input();
        ensure!(
            crate::process::wait(&mut child.child, 2)?.success()
                && child.stdout.metadata()?.len() == 1
                && child.stderr.metadata()?.len() == 0,
            "Failed pressure self-test"
        );
        return Ok("probe");
    }
    match byte(&mut child, 1, Duration::from_millis(250))? {
        None if child.child.try_wait()?.is_none() => return Ok("time_limit"),
        None => {
            ensure!(
                crate::process::wait(&mut child.child, 1)?.code() == Some(10),
                "Unexpected input rejection"
            );
            advance()?;
            return Ok("input_limit");
        }
        Some(b'A') => (),
        _ => bail!("Invalid pressure marker"),
    }
    advance()?;
    while start.elapsed() < Duration::from_millis(250) {
        ensure!(child.child.try_wait()?.is_none(), "Pressure fixture exited");
        if resident(child.child.id())? > MEMORY_KIB {
            return Ok("memory_limit");
        }
        if child.stdout.metadata()?.len() > 64 {
            return Ok("output_limit");
        }
        thread::sleep(Duration::from_millis(10));
    }
    Ok("time_limit")
}

pub(super) fn isolation(root: &Path) -> Result<()> {
    ensure!(
        cfg!(any(target_os = "macos", target_os = "linux")) && resident(std::process::id())? > 0,
        "Isolation unavailable"
    );
    pressure(PROBE, || bail!("Probe should not affect the game"))?;
    let mut race = Race::start(root, json!({"mode":"turn"}), false)?;
    let mut timings = Vec::new();
    let mut advance = || -> Result<Value> {
        let tick = timings.len() as u64 + 1;
        let start = Instant::now();
        race.send(0, true)?;
        let event = race.require(tick, [tick, 0])?;
        timings.push(start.elapsed().as_nanos());
        Ok(event)
    };
    advance()?;
    for _ in 0..2 {
        for (command, expected) in [
            (b"time\n".as_slice(), "time_limit"),
            (b"memory\n", "memory_limit"),
            (&[b'x'; 65], "input_limit"),
            (b"output\n", "output_limit"),
        ] {
            let actual = pressure(command, &mut advance)?;
            ensure!(actual == expected, "Expected {expected}, got {actual}");
        }
    }
    let result = advance()?;
    ensure!(
        result["inputs"] == json!([1, 1, 1, 1, 1, 1, 1, 1, 1, 1]) && result["winner_id"] == 8,
        "Neighbor game diverged"
    );
    race.receipt(10, None, 8)?;
    let peak = timings.iter().max().context("Missing neighbor timings")?;
    println!(
        "isolation time_limit=2 memory_limit=2 input_limit=2 output_limit=2 neighbor_steps={} neighbor_max_us={:.1}",
        timings.len(),
        *peak as f64 / 1000.0
    );
    Ok(())
}
