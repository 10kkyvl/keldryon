use super::*;
use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use tungstenite::handshake::{client::generate_key, derive_accept_key};

const WARMUP: usize = 100;
const ROUNDS: usize = 1000;
const MEMBERS: usize = 8;

pub(crate) struct Socket(pub(crate) BufReader<TcpStream>);

impl Socket {
    pub fn open(port: u16, token: &str, id: Option<u64>) -> Result<Self> {
        Self::upgrade(port, token, id, 101)?.context("Failed upgrade")
    }

    pub fn refuse(port: u16, t: &str, id: u64, status: u16) -> Result<()> {
        ensure!(status != 101 && Self::upgrade(port, t, Some(id), status)?.is_none());
        Ok(())
    }

    fn upgrade(port: u16, token: &str, id: Option<u64>, status: u16) -> Result<Option<Self>> {
        let timeout = Duration::from_secs(if id.is_some() { 4 } else { 2 });
        let stream = game::connect(port)?;
        stream.set_read_timeout(Some(timeout))?;
        stream.set_write_timeout(Some(timeout))?;
        let mut stream = BufReader::new(stream);
        let key = generate_key();
        let path = if id.is_some() { "/arena" } else { "/v1/ws" };
        ensure!(!token.contains(['\n', '\r']), "Invalid token");
        let mut req = format!(
            "GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {key}\r\nAuthorization: Bearer {token}\r\n"
        );
        if let Some(id) = id {
            req.push_str(&format!("X-Keldryon-Match: {id}\r\n"));
        }
        req.push_str("\r\n");
        stream.get_mut().write_all(req.as_bytes())?;
        let mut headers = stream.by_ref().take(8192);
        let mut line = String::new();
        headers.read_line(&mut line)?;
        ensure!(
            line.starts_with(&format!("HTTP/1.1 {status} ")),
            "Unexpected WebSocket response, expected HTTP {status}"
        );
        let expected = derive_accept_key(key.as_bytes());
        let mut accepted = false;
        loop {
            line.clear();
            ensure!(
                headers.read_line(&mut line)? > 0,
                "Incomplete upgrade headers"
            );
            if line == "\r\n" {
                break;
            }
            if let Some((k, v)) = line.split_once(':')
                && k.eq_ignore_ascii_case("Sec-WebSocket-Accept")
            {
                ensure!(
                    !accepted && v.trim() == expected,
                    "Invalid upgrade response"
                );
                accepted = true;
            }
        }
        if status == 101 {
            ensure!(accepted, "Missing upgrade response");
            Ok(Some(Self(stream)))
        } else {
            ensure!(!accepted, "Unexpected upgrade");
            Ok(None)
        }
    }

    pub fn disconnect(&self) -> Result<()> {
        self.0.get_ref().shutdown(std::net::Shutdown::Both)?;
        Ok(())
    }

    pub fn fenced(&mut self, frame: &[u8]) -> Result<()> {
        let mut byte = [0];
        match self
            .0
            .get_mut()
            .write_all(frame)
            .and_then(|_| self.0.read(&mut byte))
        {
            Ok(0) => Ok(()),
            Ok(1) if byte[0] == 0x88 => Ok(()),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::BrokenPipe
                ) =>
            {
                Ok(())
            }
            _ => bail!("Retired WebSocket still responded"),
        }
    }

    // Build masked frames before the broadcast timer starts.
    pub fn frame(command: &Value) -> Result<Vec<u8>> {
        let payload = serde_json::to_vec(command)?;
        let n = u16::try_from(payload.len())?;
        let mut mask = [0u8; 4];
        getrandom::fill(&mut mask).map_err(|_| anyhow!("Missing frame mask"))?;
        let mut bytes = vec![0x81];
        if n < 126 {
            bytes.push(0x80 | n as u8);
        } else {
            bytes.push(0xfe);
            bytes.extend(n.to_be_bytes());
        }
        bytes.extend(mask);
        bytes.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
        Ok(bytes)
    }
    pub fn send(&mut self, frame: &[u8]) -> Result<()> {
        self.0.get_mut().write_all(frame)?;
        Ok(())
    }
    pub fn read(&mut self) -> Result<Value> {
        Ok(self.read_counted(false)?.1)
    }
    pub fn read_counted(&mut self, short: bool) -> Result<(usize, Value)> {
        // Require a single unmasked text frame, including canonical length.
        let mut header = [0u8; 2];
        self.0.read_exact(&mut header)?;
        ensure!(
            header[0] == 0x81 && header[1] <= if short { 125 } else { 126 },
            "Unexpected relay frame"
        );
        let n = if header[1] == 126 {
            self.0.read_exact(&mut header)?;
            let size = usize::from(u16::from_be_bytes(header));
            ensure!((126..=4096).contains(&size), "Invalid relay size");
            size
        } else {
            usize::from(header[1])
        };
        let mut bytes = vec![0; n];
        self.0.read_exact(&mut bytes)?;
        Ok((
            n + if n < 126 { 2 } else { 4 },
            serde_json::from_slice(&bytes)?,
        ))
    }
}

pub(crate) struct Guest {
    pub socket: Socket,
    pub id: u64,
}

impl Guest {
    pub fn new(port: u16) -> Result<Self> {
        let (_,body)=game::http(port,b"POST /v1/guest HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",&[201])?;
        ensure!(body.len() == 32, "Invalid guest ticket");
        let mut socket = Socket::open(port, std::str::from_utf8(&body)?, None)?;
        let hello = socket.read()?;
        let id = hello["id"].as_u64().context("Missing guest ID")?;
        ensure!(
            hello == json!({"event":"hello","id":id}),
            "Invalid greeting"
        );
        Ok(Self { socket, id })
    }
    pub fn read(&mut self) -> Result<Value> {
        self.socket.read()
    }
    pub fn call(&mut self, cmd: Value) -> Result<Value> {
        self.socket.send(&Socket::frame(&cmd)?)?;
        self.read()
    }
    pub fn leave(&mut self) -> Result<()> {
        ensure!(
            self.call(json!({"op":"leave"}))? == json!({"event":"left"}),
            "Unexpected response to leave"
        );
        Ok(())
    }
}

struct Room {
    name: String,
    guests: Vec<Guest>,
}

fn setup(port: u16) -> Result<(Vec<Room>, Guest)> {
    let mut rooms: Vec<Room> = Vec::new();
    let mut ids = BTreeSet::new();
    for _ in 0..2 {
        let mut guests = (0..MEMBERS)
            .map(|_| Guest::new(port))
            .collect::<Result<Vec<_>>>()?;
        let joined = guests[0].call(json!({"op":"create"}))?;
        let name = joined["room"].as_str().context("missing room")?.to_owned();
        ensure!(!name.is_empty() && rooms.iter().all(|room| room.name != name));
        ensure!(joined == json!({"event":"joined","room":name}));
        for guest in &mut guests[1..] {
            ensure!(
                guest.call(json!({"op":"join","room":name}))? == joined,
                "Join failed"
            );
        }
        ids.extend(guests.iter().map(|guest| guest.id));
        rooms.push(Room { name, guests });
    }
    let extra = Guest::new(port)?;
    ensure!(ids.len() == 2 * MEMBERS && !ids.contains(&extra.id));
    Ok((rooms, extra))
}

fn broadcast(rooms: &mut [Room], sequence: usize) -> Result<u128> {
    let text = format!("{sequence:0128}");
    let sender = sequence % MEMBERS;
    let mut sends = Vec::new();
    for room in rooms.iter() {
        let frame = Socket::frame(&json!({"op":"say","room":room.name,"text":text}))?;
        let expected =
            json!({"event":"message","room":room.name,"from":room.guests[sender].id,"text":text});
        sends.push((frame, expected));
    }
    let before = Instant::now();
    for (room, (data, _)) in rooms.iter_mut().zip(&sends) {
        room.guests[sender].socket.send(data)?;
    }
    for (room, (_, expected)) in rooms.iter_mut().zip(&sends) {
        for guest in &mut room.guests {
            ensure!(guest.read()? == *expected, "Unexpected broadcast");
        }
    }
    Ok(before.elapsed().as_nanos())
}

fn overload(rooms: &mut [Room], mut extra: Guest) -> Result<()> {
    let room = rooms[0].name.clone();
    let join = json!({"op":"join","room":room});
    ensure!(extra.call(join.clone())? == json!({"event":"error","code":"room_full"}));
    broadcast(rooms, ROUNDS + WARMUP)?;
    ensure!(
        extra.call(json!({"op":"say","room":room,"text":"probe"}))?
            == json!({"event":"error","code":"not_member"})
    );
    rooms[0].guests[0].leave()?;
    ensure!(extra.call(join)? == json!({"event":"joined","room":room}));
    let mut previous = std::mem::replace(&mut rooms[0].guests[0], extra);
    broadcast(rooms, 0)?;
    previous.leave()?;
    for room in rooms {
        for guest in &mut room.guests {
            guest.leave()?;
        }
    }
    Ok(())
}

pub fn load(root: &Path, args: &[String]) -> Result<()> {
    ensure!(args.is_empty(), "Usage: cargo xtask load");
    let path = binary(root, false)?;
    let env = Env::from([
        ("KELDRYON_HOST".into(), "127.0.0.1".into()),
        ("KELDRYON_PORT".into(), "0".into()),
    ]);
    let mut stage = "startup";
    let mut times = Vec::new();
    let start = Instant::now();
    let check = || -> Result<()> {
        ensure!(start.elapsed() < Duration::from_secs(30), "Load timed out");
        Ok(())
    };
    let result = (|| -> Result<Duration> {
        let game = Game::start(&path, &env)?;
        stage = "setup";
        let (mut rooms, extra) = setup(game.port)?;
        stage = "warmup";
        for i in 0..WARMUP {
            check()?;
            broadcast(&mut rooms, i)?;
        }
        stage = "delivery";
        let measured = Instant::now();
        for i in WARMUP..(WARMUP + ROUNDS) {
            check()?;
            times.push(broadcast(&mut rooms, i)?);
        }
        let elapsed = measured.elapsed();
        stage = "overload";
        overload(&mut rooms, extra)?;
        drop(rooms);
        stage = "shutdown";
        game.stop()?;
        check()?;
        Ok(elapsed)
    })();
    let Ok(elapsed) = result else {
        bail!(
            "stage={stage} samples={} errors=1 cause=relay_check_failed",
            times.len()
        );
    };
    times.sort_unstable();
    let pct = |p| percentile_ns(&times, p) as f64 / 1000.;
    println!(
        "samples={ROUNDS} deliveries={} errors=0 elapsed_ms={:.2} total_ms={:.2} p50_us={:.2} p95_us={:.2} p99_us={:.2} room_full=1 recovery=ok",
        ROUNDS * 2 * MEMBERS,
        ms(elapsed),
        ms(start.elapsed()),
        pct(50),
        pct(95),
        pct(99)
    );
    Ok(())
}
