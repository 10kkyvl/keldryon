//! End-to-end RPC contract checks on a disposable database. Keep startup,
//! migration replay and the second authenticated session in every focused run.
use crate::{
    clients,
    game::{self, Env, Game},
    pg::{self, Cluster},
    process,
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Barrier,
    thread,
    time::Duration,
};

mod admin;
mod data;
mod economy;
mod extensions;
mod oidc;
mod party;
pub use oidc::oidc;
mod auth;
mod boundary;
mod budget;
mod gameplay;
mod journey;
mod lobby;
mod social;
mod stream;

struct Suite {
    db: Cluster,
    binary: PathBuf,
    env: Env,
    admin: String,
}
impl Suite {
    fn new(root: &Path) -> Result<Self> {
        let db = Cluster::new()?;
        db.sql("postgres", "CREATE ROLE migrator LOGIN")?;
        db.sql(
            "postgres",
            "CREATE DATABASE alpha OWNER migrator TEMPLATE template0",
        )?;
        let admin = random(32)?;
        let env = Env::from([
            ("KELDRYON_HOST".into(), "127.0.0.1".into()),
            ("KELDRYON_PORT".into(), "0".into()),
            ("KELDRYON_DATABASE_URL".into(), db.url("alpha", "migrator")),
            ("KELDRYON_ADMIN_TOKEN".into(), admin.clone()),
        ]);
        let suite = Self {
            db,
            binary: game::binary(root),
            env,
            admin,
        };
        suite.reject(&suite.env)?;
        game::migrate(&suite.binary, &suite.env)?;
        let mut invalid = suite.env.clone();
        invalid.insert("KELDRYON_ADMIN_TOKEN".into(), "invalid-key".into());
        suite.reject(&invalid)?;
        suite.sql("INSERT INTO keldryon.schema_migrations(version) VALUES(999)")?;
        suite.reject(&suite.env)?;
        suite.sql("DELETE FROM keldryon.schema_migrations WHERE version=999")?;
        Ok(suite)
    }
    fn reject(&self, environment: &Env) -> Result<()> {
        let r = process::output(
            Command::new(&self.binary)
                .env_clear()
                .envs(environment)
                .stdin(Stdio::null()),
            20,
        )?;
        ensure!(
            !r.status.success()
                && r.stdout.is_empty()
                && serde_json::from_slice::<Value>(&r.stderr)?["event"] == "error",
            "Invalid startup rejection"
        );
        for key in ["KELDRYON_DATABASE_URL", "KELDRYON_ADMIN_TOKEN"] {
            ensure!(
                !String::from_utf8_lossy(&r.stderr).contains(&environment[key]),
                "Unexpected settings in startup error"
            );
        }
        Ok(())
    }
    fn sql(&self, stmt: &str) -> Result<String> {
        self.db.sql_as("alpha", "migrator", stmt)
    }
    fn start(&self) -> Result<Game> {
        Game::start(&self.binary, &self.env)
    }
    fn worker(&self, name: &str) -> Env {
        let mut env = self.env.clone();
        for (k, v) in [
            ("KELDRYON_NODE_NAME", name),
            ("KELDRYON_NODE_REGION", "test"),
            ("KELDRYON_NODE_SLOTS", "1"),
        ] {
            env.insert(k.into(), v.into());
        }
        env
    }
    fn blocked(
        &self,
        service: u8,
        lock: &str,
        advance: &str,
        request: impl FnOnce() -> Result<Value>,
    ) -> Result<Value> {
        pg::while_blocked(|s| self.sql(s), service, lock, advance, request)
    }
}
fn random(n: usize) -> Result<String> {
    let mut bytes = vec![0; n];
    getrandom::fill(&mut bytes).map_err(|_| anyhow!("Missing entropy"))?;
    Ok(bytes.iter().map(|x| format!("{x:02x}")).collect())
}
fn players<const N: usize>(g: &Game) -> Result<[Value; N]> {
    (0..N)
        .map(|_| g.register())
        .collect::<Result<Vec<_>>>()?
        .try_into()
        .map_err(|_| anyhow!("Unexpected account count"))
}
fn num(value: &Value) -> Result<u64> {
    value.as_u64().context("Expected an integer")
}
fn array(value: &Value) -> Result<&[Value]> {
    value
        .as_array()
        .map(Vec::as_slice)
        .context("Expected a list")
}
fn token(player: &Value) -> Result<&str> {
    player["token"].as_str().context("Missing token")
}
fn login(g: &Game, p: &Value) -> Result<Value> {
    g.call(
        "auth.login",
        json!({"name":p["name"],"secret":p["secret"]}),
        None,
        200,
    )
}
fn rpc(g: &Game, op: &str, body: Value, t: &str) -> Result<Value> {
    g.call(op, body, Some(t), 200)
}
fn deny(g: &Game, op: &str, body: Value, t: &str, status: u16) -> Result<Value> {
    g.call(op, body, Some(t), status)
}
fn add(key: &Value, extra: Value) -> Value {
    let mut result = key.clone();
    result
        .as_object_mut()
        .expect("object key")
        .extend(extra.as_object().expect("object fields").clone());
    result
}
fn race<const N: usize>(f: impl Fn(usize) -> Result<Value> + Sync) -> Result<[Value; N]> {
    let gate = Barrier::new(N);
    thread::scope(|scope| {
        let handles: Vec<_> = (0..N)
            .map(|i| {
                let (gate, f) = (&gate, &f);
                scope.spawn(move || {
                    gate.wait();
                    f(i)
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().map_err(|_| anyhow!("Request failed"))?)
            .collect::<Result<Vec<_>>>()?
            .try_into()
            .map_err(|_| anyhow!("Wrong number of replies"))
    })
}

fn node(root: &Path, script: &str, ports: &[u16], input: &[u8], seconds: u64) -> Result<()> {
    use std::io::{Seek, Write};
    let mut data = tempfile::tempfile()?;
    data.write_all(input)?;
    data.rewind()?;
    let mut cmd = Command::new("node");
    cmd.current_dir(root)
        .arg(format!("sdk/{script}.mjs"))
        .args(ports.iter().map(u16::to_string))
        .stdin(data);
    if script == "routing" && !input.is_empty() {
        cmd.arg("replacement");
    }
    ensure!(
        process::status(&mut cmd, seconds)?.success(),
        "SDK scenario {script} failed"
    );
    Ok(())
}
fn sdk(root: &Path, s: &Suite, g: &Game) -> Result<()> {
    node(root, "smoke", &[g.port], s.admin.as_bytes(), 30)?;
    for name in ["objects", "installed", "slots", "inbox", "rotation"] {
        node(root, name, &[g.port], &[], 30)?
    }
    let peer = s.start()?;
    node(root, "routing", &[g.port, peer.port], &[], 18)?;
    peer.stop()?;
    println!("Base SDK and routed moves OK");
    Ok(())
}
fn rotation(root: &Path, s: &Suite) -> Result<()> {
    let worker = s.worker("rotating");
    let left = Game::start(&s.binary, &worker)?;
    let (key, tokens) = clients::start_match(&left, "sparks")?;
    let right = Game::start(&s.binary, &worker)?;
    node(
        root,
        "routing",
        &[left.port, right.port],
        &serde_json::to_vec(&add(&key, json!({"token":tokens[0]})))?,
        12,
    )?;
    right.stop()?;
    left.stop()?;
    println!("SDK OK");
    Ok(())
}

pub fn alpha(root: &Path, args: &[String]) -> Result<()> {
    let full = args.is_empty();
    if full {
        game::COVERED
            .set(Default::default())
            .map_err(|_| anyhow!("Coverage already active"))?;
    }
    let s = Suite::new(root)?;
    if full || args.iter().any(|n| n == "budget") {
        let g = s.start()?;
        budget::run(&s, &g)?;
        g.stop()?;
        println!("budget OK");
    }
    if full || args.iter().any(|n| n == "dispatch") {
        clients::dispatch(root, &s.env, &s.db)?;
    }
    let g = s.start()?;
    let mut extensions = None;
    let mut data = None;
    let mut auth = None;
    let scenarios: Vec<_> = if full {
        vec![
            "auth",
            "data",
            "economy",
            "game",
            "lobby",
            "social",
            "admin",
            "party",
            "extensions",
            "stream",
        ]
    } else {
        args.iter().map(String::as_str).collect()
    };
    for name in scenarios {
        match name {
            "dispatch" | "budget" => continue,
            "admin" => admin::run(&s, &g)?,
            "party" => party::run(&s, &g)?,
            "economy" => economy::run(&s, &g)?,
            "extensions" => extensions = Some(extensions::run(&s, &g)?),
            "data" => data = Some(data::run(&s, &g)?),
            "auth" => auth = Some(auth::run(&s, &g)?),
            "social" => social::run(&s, &g)?,
            "game" => gameplay::run(&s, &g)?,
            "lobby" => lobby::run(&s, &g)?,
            "stream" => stream::run(&s, &g)?,
            "sdk" => sdk(root, &s, &g)?,
            _ => bail!("Unknown scenario"),
        }
        println!("{name} OK");
    }
    let state = journey::begin(&g)?;
    if full {
        boundary::run(root, &s, &g)?
    }
    g.stop()?;
    game::migrate(&s.binary, &s.env)?;
    let mut no_admin = s.env.clone();
    no_admin.remove("KELDRYON_ADMIN_TOKEN");
    let g = Game::start(&s.binary, &no_admin)?;
    ensure!(
        deny(&g, "admin.overview", json!({}), &s.admin, 403)? == json!({"error":"admin_disabled"})
    );
    if let Some(state) = extensions {
        extensions::after(&g, state)?;
    }
    if let Some(state) = data {
        data::after(&s, &g, state)?;
    }
    if let Some(state) = auth {
        auth::after(&s, &g, state)?;
    }
    journey::resume(&s, &g, &state)?;
    if full {
        boundary::outage(&s, &g, token(&state.guest)?)?
    }
    g.stop()?;
    if full {
        clients::team_smoke(root, &s.env)?;
        crate::database::tournament_smoke(s.start()?)?;
        let worker = s.worker("standby");
        let g = Game::start(&s.binary, &worker)?;
        let nodes = rpc(&g, "admin.nodes", json!({}), &s.admin)?;
        let list = nodes["nodes"].as_array().context("Expected nodes")?;
        ensure!(list.len() == 1 && list[0]["name"] == "standby" && list[0]["free"] == 1);
        for (seconds, free) in [(5, 0), (0, 1)] {
            let change = json!({"name":list[0]["name"],"generation":list[0]["generation"],"seconds":seconds});
            ensure!(rpc(&g, "admin.drain", change, &s.admin)?["free"] == free);
        }
        g.stop()?;
        clients::studio_to_arena(root, &worker)?;
        let covered = game::COVERED
            .get()
            .context("Missing coverage")?
            .lock()
            .map_err(|_| anyhow!("Coverage interrupted"))?;
        let schema = game::schema(root)?;
        let missing: Vec<_> = schema.keys().filter(|op| !covered.contains(*op)).collect();
        ensure!(missing.is_empty(), "Missing scenarios {missing:?}");
        println!("{} RPC contracts checked on live responses", covered.len());
    }
    if args.iter().any(|name| name == "sdk") {
        rotation(root, &s)?
    }
    s.db.close()?;
    println!("Migration replay, restart, ownership and expiry OK");
    Ok(())
}
