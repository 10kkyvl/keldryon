//! Verify HTTPS, WSS, owner routing and recovery after a committed move loses its reply.
mod build;
mod fault;
mod proxy;
pub(super) mod wire;

use super::*;
use crate::database::projects::Projects;
use fault::Fixture;
use proxy::Proxy;
use std::{
    io::{Seek, Write},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use tempfile::tempfile;

fn until(mut ready: impl FnMut() -> Result<bool>) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(7);
    while Instant::now() < deadline {
        match ready() {
            Ok(true) => return Ok(()),
            Ok(false) => (),
            Err(err)
                if err
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() != std::io::ErrorKind::InvalidData) => {}
            Err(err) => return Err(err),
        }
        thread::sleep(Duration::from_millis(50));
    }
    bail!("Gateway did not reach expected state")
}

fn edge_client(
    client: &Client,
    gateway: &Proxy<'_>,
    invalid: &Path,
    a: &Game,
    b: &Game,
) -> Result<()> {
    let player = a.register()?;
    let peer = a.register()?;
    let token = player["token"].as_str().context("Missing player token")?;
    let other = peer["token"].as_str().context("Missing peer token")?;
    let rules = json!({"region":"edge","turn_seconds":60,"ruleset":"sparks"});
    ensure!(
        a.call("queue.join", rules.clone(), Some(token), 200)?["state"] == "queued",
        "Missing queued player"
    );
    let id = a.call("queue.join", rules, Some(other), 200)?["match_id"]
        .as_i64()
        .context("Missing game")?;
    let key = json!({"match_id":id});
    let ready = json!({"match_id":id,"accept":true});
    a.call("match.ready", ready.clone(), Some(token), 200)?;
    let route = || a.call("match.route", key.clone(), Some(token), 200);
    let old = route()?;
    ensure!(
        old["owner"] == old["node"],
        "First server does not own match"
    );
    until(|| Ok(route()?["owner"].is_null()))?;
    ensure!(
        b.call("match.ready", ready, Some(other), 200)?["state"] == "playing",
        "Second server could not start match"
    );
    a.call(
        "profile.put",
        json!({"owner_id":player["id"],"version":0,"data":{"level":1}}),
        Some(token),
        200,
    )?;
    let next = route()?;
    let node = next["node"].as_str().context("Entry node missing")?;
    let owner = next["owner"].as_str().context("New owner missing")?;
    ensure!(
        !owner.is_empty()
            && node != owner
            && next["epoch"] == old["epoch"].as_i64().context("Missing epoch")? + 1,
        "Expected one change of match owner"
    );
    let cut = Fixture::new(gateway.dir)?;
    let wrong = Fixture::new(invalid)?;
    let mut input = tempfile()?;
    writeln!(
        input,
        "{} {}",
        player["name"].as_str().context("Name missing")?,
        player["secret"]
            .as_str()
            .context("Temporary login missing")?
    )?;
    input.rewind()?;
    let mut cmd = client.command()?;
    let ca = gateway.dir.join("ca.crt");
    let port = gateway.api.port;
    clean(&mut cmd, port)
        .env("NODE_EXTRA_CA_CERTS", &ca)
        .env("EDGE_CA", &ca)
        .env("NODE_A", node)
        .env("NODE_B", owner)
        .env("EDGE_A", format!("https://localhost:{port}"))
        .env("EDGE_B", format!("https://localhost:{}", cut.port()?))
        .env("EDGE_BAD", format!("https://localhost:{}", wrong.port()?))
        .env("MATCH_ID", id.to_string())
        .stdin(input);
    let done = AtomicBool::new(false);
    let attempts = thread::scope(|scope| -> Result<_> {
        let owner = scope.spawn(|| cut.serve(&done, b));
        let bad = scope.spawn(|| wrong.serve(&done, b));
        let result = success(&mut cmd, 18);
        done.store(true, Ordering::Release);
        let rejected = bad
            .join()
            .map_err(|_| anyhow::anyhow!("Untrusted endpoint interrupted"))??;
        ensure!(
            rejected.requests == 0,
            "Client sent HTTP to an untrusted endpoint"
        );
        let record = owner
            .join()
            .map_err(|_| anyhow::anyhow!("Owner fixture interrupted"))??;
        let output = result?;
        let godot = client.lang == "godot";
        let mut lines = output.stdout.split(|b| *b == b'\n').filter(|l| {
            !l.is_empty()
                && !l.starts_with(b"Godot Engine ")
                && !(godot && l.starts_with(b"mbedtls error: "))
        });
        ensure!(
            (godot || output.stderr.is_empty())
                && lines.next() == Some(b"edge=ok".as_slice())
                && lines.next().is_none(),
            "Unexpected edge client output"
        );
        Ok(record)
    })?;
    ensure!(
        attempts.commits.len() == 1,
        "Missing or duplicate committed move"
    );
    let actual = a.call("match.get", key, Some(other), 200)?;
    ensure!(
        actual == attempts.commits[0] && actual["version"] == 1,
        "Move did not reconcile after lost reply"
    );
    println!(
        "{} HTTPS, WSS, untrusted certificate, unknown owner and lost reply OK",
        client.lang
    );
    Ok(())
}

fn check(root: &Path, work: &Path, programs: &[Client], probe: Option<&Path>) -> Result<()> {
    let cluster = Cluster::new()?;
    let projects = Projects::provision(root, &cluster)?;
    let env = projects.game("first", USER)?;
    let admin = &env["KELDRYON_ADMIN_TOKEN"];
    let trusted = work.join("trusted");
    let invalid = work.join("untrusted");
    proxy::issue(&trusted, true)?;
    proxy::issue(&invalid, true)?;
    let a = Game::start(&binary(root), &env)?;
    let b = Game::start(&binary(root), &env)?;
    let account = a.register()?;
    Proxy::run(root, &trusted, a.port, false, |proxy| {
        proxy.verify(root, &account, admin)?;
        if let Some(player) = probe {
            proxy.probe(player, json!({}))?;
            println!("Separate client HTTPS and WSS OK");
        }
        for client in programs {
            edge_client(client, proxy, &invalid, &a, &b)
                .with_context(|| format!("{} gateway check failed", client.lang))?;
        }
        Ok(())
    })?;
    if let Some(player) = probe {
        arena::dedicated(root, &a, admin, |port, setup| {
            Proxy::run(root, &trusted, port, true, |proxy| {
                proxy.probe(player,json!({"tickets":[setup["first_ticket"],setup["second_ticket"]],"winner":setup["first_id"]}))
            })
        })?;
        println!("Separate client standalone WSS, result and one reward OK");
    }
    let account = a.register()?;
    let me = a.call("auth.me", json!({}), account["token"].as_str(), 200)?;
    ensure!(
        me["id"].as_i64().is_some_and(|id| id > 0),
        "Local API unavailable after gateway removal"
    );
    println!("Local API still available after gateway removal");
    a.stop()?;
    b.stop()?;
    drop(projects);
    cluster.close()
}

pub fn installed_edge(root: &Path, programs: &[(&str, &Path, &[String])]) -> Result<()> {
    let work = Builder::new().prefix("keldryon-install-edge-").tempdir()?;
    check(root, work.path(), &Client::installed(programs)?, None)
}

pub fn edge(root: &Path, args: &[String]) -> Result<()> {
    let mut args = args.iter();
    let (mut only, mut engine) = (None, None);
    while let Some(opt) = args.next() {
        match opt.as_str() {
            "--engine" if engine.is_none() => engine = Some(args_value(&mut args, opt)?),
            "--only" if only.is_none() => {
                let lang = args_value(&mut args, opt)?;
                ensure!(CLIENTS.contains(&lang), "Unknown SDK");
                only = Some(lang);
            }
            _ => bail!("Unexpected edge option"),
        }
    }
    let engine = engine.context("Use --engine PATH")?;
    proxy::docker(&["image", "inspect", proxy::NGINX, build::IMAGE]).context(
        "Load nginx:1.30.7-alpine and rust:1.99-slim-bookworm before running edge checks",
    )?;
    let work = Builder::new().prefix("keldryon-edge-").tempdir()?;
    let programs = CLIENTS
        .iter()
        .filter(|&&lang| only.is_none_or(|v| v == lang))
        .map(|lang| Client::prepare("edge", lang, root, work.path(), engine))
        .collect::<Result<Vec<_>>>()?;
    let player = build::probe(root, work.path())?;
    check(root, work.path(), &programs, Some(&player))
}
