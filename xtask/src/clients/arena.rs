//! Run each SDK in both seats and reconcile worker receipts with the durable award.
mod assignment;
mod dispatch;
mod drill;
mod pressure;

use super::peer::Peer;
use super::*;
pub use assignment::assignment;
pub use dispatch::{dispatch, studio_to_arena};
pub use drill::arena;
use std::{
    io::{Seek, Write},
    net::{Ipv4Addr, Shutdown, TcpStream},
    time::Duration,
};
use tempfile::tempfile;
use tungstenite::{HandshakeError, WebSocket, client::IntoClientRequest};

impl Client {
    fn play(&self, port: u16, token: &str, id: i64, worker: u16, run: bool) -> Result<()> {
        let mut input = tempfile()?;
        writeln!(input, "{token}")?;
        input.rewind()?;
        let mut cmd = self.command()?;
        let result = success(
            clean(&mut cmd, port)
                .env("MATCH_ID", id.to_string())
                .env("ARENA_PORT", worker.to_string())
                .env("RUN", if run { "1" } else { "0" })
                .env("ACTIVE", if worker == 0 { "1" } else { "0" })
                .stdin(input),
            20,
        )
        .with_context(|| format!("{} Arena example failed", self.lang))?;
        let mut lines = result
            .stdout
            .split(|b| *b == b'\n')
            .filter(|line| !line.is_empty() && !line.starts_with(b"Godot Engine "));
        ensure!(
            result.stderr.is_empty()
                && lines.next() == Some(b"arena=ok".as_slice())
                && lines.next().is_none(),
            "Invalid Arena output from {}",
            self.lang
        );
        Ok(())
    }
}

// Installed checks always use a caller-selected consumer. No source-tree SDK fallback.
pub fn installed_arena(root: &Path, programs: &[(&str, &Path, &[String])]) -> Result<()> {
    let clients = Client::installed(programs)?;
    check(root, &clients, true)
}

struct Match<'a> {
    id: i64,
    tokens: [&'a str; 2],
    game: &'a Game,
}

impl Match<'_> {
    fn pair(&self, left: &Client, right: &Client, worker: u16) -> Result<()> {
        let port = self.game.port;
        thread::scope(|scope| {
            let first = scope.spawn(|| left.play(port, self.tokens[0], self.id, worker, true));
            let second = right.play(port, self.tokens[1], self.id, worker, false);
            first
                .join()
                .map_err(|_| anyhow::anyhow!("Arena player interrupted"))??;
            second
        })
    }

    fn key(&self) -> Value {
        json!({"match_id":self.id})
    }

    fn start(&self, root: &Path, admin: &str, turn: bool) -> Result<Worker> {
        let mut setup = self.game.call(
            "admin.allocate",
            json!({"match_id":self.id,"server":"local"}),
            Some(admin),
            200,
        )?;
        let server = setup
            .as_object_mut()
            .and_then(|obj| obj.remove("server_token"))
            .context("Missing assignment")?;
        if turn {
            setup["mode"] = json!("turn");
        }
        let token = server.as_str().context("Missing server token")?.to_owned();
        let worker = Worker::launch(root, setup, token.clone())?;
        ensure!(
            self.game
                .call("server.started", self.key(), Some(&token), 200)?
                == json!({"started":true}),
            "Server did not start"
        );
        Ok(worker)
    }

    fn standalone(
        &self,
        root: &Path,
        admin: &str,
        run: impl FnOnce(u16, &Value) -> Result<()>,
    ) -> Result<()> {
        let worker = self.start(root, admin, false)?;
        run(worker.port, &worker.setup)?;
        let mut receipt = Worker::finish(worker.peer, worker.port)?;
        let event = receipt.as_object_mut().and_then(|obj| obj.remove("event"));
        ensure!(
            event == Some(json!("result"))
                && receipt["match_id"] == self.id
                && receipt["winner_id"] == worker.setup["first_id"]
                && receipt["ticks"]
                    .as_u64()
                    .is_some_and(|n| (10..=240).contains(&n)),
            "Unexpected Arena receipt"
        );
        for recorded in [true, false] {
            ensure!(
                self.game
                    .call("server.result", receipt.clone(), Some(&worker.token), 200)?
                    == json!({"recorded":recorded}),
                "Arena result replay mismatch"
            );
        }
        Ok(())
    }

    fn boundary(&self, root: &Path, case: &str, token: &str, worker: u16) -> Result<Peer> {
        let mut cmd = Command::new("node");
        cmd.current_dir(root.join("sdk")).arg("arena.mjs");
        clean(&mut cmd, self.game.port)
            .env("MATCH_ID", self.id.to_string())
            .env("ARENA_PORT", worker.to_string())
            .env("CASE", case);
        let mut peer = Peer::spawn(&mut cmd)?;
        peer.send(token)?;
        peer.close_input();
        Ok(peer)
    }

    fn probe(
        &self,
        root: &Path,
        pg: &Cluster,
        admin: &str,
        foreign: &str,
        case: &str,
    ) -> Result<()> {
        let worker = self.start(root, admin, true)?;
        let reject = || -> Result<()> {
            ensure!(
                self.game
                    .call("arena.ticket", self.key(), Some(foreign), 404)?
                    == json!({"error":"not_found"}),
                "Foreign player received seat information"
            );
            Ok(())
        };
        reject()?;
        for (token, key) in self
            .tokens
            .into_iter()
            .zip(["first_ticket", "second_ticket"])
        {
            let reply = self
                .game
                .call("arena.ticket", self.key(), Some(token), 200)?;
            ensure!(
                reply["ticket"] == worker.setup[key] && reply["ticket"].is_string(),
                "Incorrect Arena seat"
            );
        }
        ensure!(
            worker.setup["first_ticket"] != worker.setup["second_ticket"],
            "Repeated ticket"
        );
        let mut first = worker.join("first_ticket", true)?;
        let mut second = self.boundary(root, case, self.tokens[1], worker.port)?;
        ensure!(
            snapshot(&mut first)?["ticks"] == 0,
            "Missed initial snapshot"
        );
        if case == "transport" {
            ensure!(
                snapshot(&mut first)?["positions"] == json!([0, 1]),
                "Unexpected positions"
            );
            first.get_mut().shutdown(Shutdown::Both)?;
        }
        second.expect("boundary=ok", 8)?;
        second.finish(2)?;
        let stopped = Worker::finish(worker.peer, worker.port)?;
        ensure!(
            stopped["event"] == "stopped" && stopped["ticks"] == u8::from(case == "transport"),
            "Worker failed to stop cleanly"
        );
        for token in self.tokens {
            ensure!(
                self.game.call("wallet.get", json!({}), Some(token), 200)? == json!({"coins":0}),
                "Incomplete Arena paid out"
            );
        }
        pg.sql_as("clients",USER,&format!("UPDATE keldryon.arena_dispatch SET issued_at=statement_timestamp()-interval '11 seconds' WHERE match_id={}",self.id))?;
        let mut expired = self.boundary(root, "expired", self.tokens[0], worker.port)?;
        expired.expect("boundary=ok", 8)?;
        expired.finish(2)?;
        reject()
    }
}

fn snapshot(stream: &mut WebSocket<TcpStream>) -> Result<Value> {
    let packet = stream
        .read()
        .map_err(|_| anyhow::anyhow!("Missing Arena frame"))?;
    ensure!(packet.is_text(), "Not a text frame");
    Ok(serde_json::from_slice(&packet.into_data())?)
}

struct Worker {
    peer: Peer,
    token: String,
    setup: Value,
    port: u16,
}

impl Worker {
    fn launch(root: &Path, setup: Value, token: String) -> Result<Self> {
        let mut peer = Peer::spawn(Command::new(binary(root)).arg("arena").env_clear())?;
        peer.send(&serde_json::to_string(&setup)?)?;
        peer.close_input();
        let ready: Value = serde_json::from_str(&peer.line(3)?)?;
        let port = ready["port"]
            .as_u64()
            .and_then(|v| u16::try_from(v).ok())
            .context("Bad Arena port")?;
        ensure!(
            port > 0 && ready == json!({"event":"ready", "port":port}),
            "Bad Arena ready event"
        );
        Ok(Self {
            peer,
            port,
            token,
            setup,
        })
    }

    fn seat(&self, ticket: &str, rejected: bool) -> Result<Option<WebSocket<TcpStream>>> {
        let connect = || {
            let limit = Duration::from_secs(2);
            let stream =
                TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, self.port).into(), limit)?;
            stream.set_read_timeout(Some(limit))?;
            stream.set_write_timeout(Some(limit))?;
            let mut req = format!("ws://127.0.0.1:{}/arena", self.port).into_client_request()?;
            req.headers_mut()
                .insert("Authorization", format!("Bearer {ticket}").parse()?);
            Ok::<_, anyhow::Error>(tungstenite::client(req, stream))
        };

        if rejected {
            ensure!(
                matches!(connect()?,Err(HandshakeError::Failure(tungstenite::Error::Http(response))) if response.status().as_u16()==401),
                "Unexpected seat acceptance"
            );
            return Ok(None);
        }
        let (socket, _) = connect()?.map_err(|_| anyhow::anyhow!("Seat rejected"))?;
        Ok(Some(socket))
    }
    fn join(&self, field: &str, duplicate: bool) -> Result<WebSocket<TcpStream>> {
        let ticket = self.setup[field].as_str().context("Missing seat ticket")?;
        let socket = self.seat(ticket, false)?.context("Missing socket")?;
        if duplicate {
            self.seat(ticket, true)?;
        }
        Ok(socket)
    }
    fn finish(mut peer: Peer, port: u16) -> Result<Value> {
        let message = serde_json::from_str(&peer.line(3)?)?;
        peer.finish(2)?;
        ensure!(
            TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, port).into(), Duration::from_secs(1))
                .is_err(),
            "Worker listener still active"
        );
        Ok(message)
    }
}

pub fn arena_clients(root: &Path, args: &[String]) -> Result<()> {
    let work = Builder::new().prefix("Arena SDK ").tempdir()?;
    let opt = Options::parse(args, false)?;
    let names = match opt.language {
        Some(lang) => vec![lang, if lang == "ts" { "lua" } else { "ts" }],
        None => CLIENTS.to_vec(),
    };
    let programs = names
        .into_iter()
        .map(|lang| Client::prepare("arena", lang, root, work.path(), opt.engine()))
        .collect::<Result<Vec<_>>>()?;
    check(root, &programs, false)
}

fn check(root: &Path, programs: &[Client], consumer: bool) -> Result<()> {
    let (pg, mut env) = project(root, "clients")?;
    let pairs = if consumer { 1 } else { programs.len() };
    for (mode, label) in [("0", "worker"), ("1", "turn"), ("fixed", "fixed")] {
        env.insert("KELDRYON_ARENA_RESUME".into(), mode.into());
        let game = Game::start(&binary(root), &env)?;
        let admin = &env["KELDRYON_ADMIN_TOKEN"];
        for i in 0..pairs {
            let left = &programs[i];
            let right = &programs[(i + 1) % programs.len()];
            let players = [game.register()?, game.register()?];
            let (id, tokens) = start_match_with(&game, &players, "arena")?;
            let race = Match {
                id,
                tokens,
                game: &game,
            };
            let first =
                game.call("match.get", race.key(), Some(tokens[0]), 200)?["first_id"].clone();
            if mode == "0" {
                race.standalone(root, admin, |port, _| race.pair(left, right, port))?;
            } else {
                race.pair(left, right, 0)?;
            }
            for (token, coins) in tokens.into_iter().zip([10, 0]) {
                let state = game.call("match.get", race.key(), Some(token), 200)?;
                ensure!(
                    state["state"] == "finished"
                        && state["winner_id"] == first
                        && first.is_number(),
                    "Unexpected winner"
                );
                ensure!(
                    game.call("wallet.get", json!({}), Some(token), 200)? == json!({"coins":coins}),
                    "Incorrect Arena reward"
                );
            }
            ensure!(pg.sql_as("clients",USER,&format!("SELECT count(*),sum(points),sum(coins) FROM keldryon.wallet_ledger JOIN keldryon.arena_results USING(match_id) WHERE match_id={id}"))? == "1|1|10","Missing or duplicated Arena result");
            println!("{} + {} {label} arena=ok", left.lang, right.lang);
        }
        if mode == "0" && !consumer {
            let outsider = game.register()?;
            let foreign = outsider["token"]
                .as_str()
                .context("Missing outsider token")?;
            for case in ["cancelled", "transport"] {
                let players = [game.register()?, game.register()?];
                let (id, tokens) = start_match_with(&game, &players, "arena")?;
                Match {
                    id,
                    tokens,
                    game: &game,
                }
                .probe(root, &pg, admin, foreign, case)?;
            }
        }
        game.stop()?;
        if consumer {
            break;
        }
    }
    pg.close()
}

pub(super) fn dedicated(
    root: &Path,
    game: &Game,
    admin: &str,
    run: impl FnOnce(u16, &Value) -> Result<()>,
) -> Result<()> {
    let players = [game.register()?, game.register()?];
    let (id, tokens) = start_match_with(game, &players, "arena")?;
    Match { id, tokens, game }.standalone(root, admin, run)?;
    for (token, coins) in tokens.into_iter().zip([10, 0]) {
        ensure!(
            game.call("wallet.get", json!({}), Some(token), 200)?["coins"] == coins,
            "Wrong reward after WSS"
        );
    }
    Ok(())
}

pub(super) fn wait_stopped(id: u32) -> Result<()> {
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    let pid: libc::pid_t = id.try_into()?;
    loop {
        let mut status = 0;
        // SAFETY: status is writable and this is our own live child.
        let found = unsafe { libc::waitpid(pid, &mut status, libc::WUNTRACED | libc::WNOHANG) };
        if found == pid {
            ensure!(libc::WIFSTOPPED(status), "Worker exited before suspension");
            return Ok(());
        }
        ensure!(
            found == 0 && std::time::Instant::now() < deadline,
            "Could not suspend worker"
        );
        thread::sleep(Duration::from_millis(5));
    }
}
