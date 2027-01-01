//! Compile the SDK calls rendered on the website, run them against a loopback
//! recorder and check both request bytes and each client's typed error path.
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::BTreeSet,
    env, fs,
    io::{BufRead, BufReader, ErrorKind, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    path::Path,
    process::{Command, Stdio},
    thread,
    time::Duration,
};

use super::schema;
use crate::process::output;

const CALLS: &str = r#"
import {methods} from './src/lib/server/content.js';
import {calls} from './src/lib/server/calls.js';
console.log(JSON.stringify(methods.map(m=>({name:m.name,...calls(m)}))));
"#;

#[derive(Deserialize)]
struct Example {
    name: String,
    role: String,
    values: Value,
    sdk: [String; 5],
}

impl Example {
    fn verify(&self, target: &str, body: &Value, auth: Option<&str>) -> Result<()> {
        let expected = match self.role.as_str() {
            "public" => None,
            "player" => Some(format!("Bearer {}", "a".repeat(64))),
            "admin" => Some(format!("Bearer {}", "k".repeat(32))),
            "server" => Some(format!("Bearer arena_{}", "b".repeat(64))),
            _ => bail!("Unknown SDK role"),
        };
        ensure!(
            target == format!("/v1/rpc/{}", self.name)
                && body == &self.values
                && expected.as_deref() == auth,
            "Request drift at {}",
            self.name
        );
        Ok(())
    }
}

// Only accept bounded, single-request POSTs. Never echo payloads or headers.
fn record(mut stream: TcpStream, example: &Example) -> Result<()> {
    let timeout = Some(Duration::from_secs(5));
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(timeout)?;
    stream.set_write_timeout(timeout)?;
    let mut reader = BufReader::new(&stream);
    let mut headers = reader.by_ref().take(16_384);
    let mut line = String::new();
    headers.read_line(&mut line)?;
    let mut first = line.split_whitespace();
    ensure!(first.next() == Some("POST"), "Expected SDK POST");
    let target = first.next().context("Missing RPC path")?;
    let mut len = None;
    let mut auth = None;
    let mut header = String::new();
    loop {
        header.clear();
        ensure!(headers.read_line(&mut header)? > 0, "Truncated SDK headers");
        if header == "\r\n" {
            break;
        }
        let (name, value) = header.split_once(':').context("Malformed SDK header")?;
        if name.eq_ignore_ascii_case("Content-Length") {
            ensure!(len.is_none(), "Duplicate SDK content length");
            len = Some(value.trim().parse::<usize>()?);
        } else if name.eq_ignore_ascii_case("Authorization") {
            ensure!(auth.is_none(), "Duplicate SDK authorization");
            auth = Some(value.trim().to_owned());
        }
    }
    let len = len.context("Missing SDK content length")?;
    ensure!(len <= 16_384, "Oversized SDK request");
    let mut body = vec![0; len];
    reader.read_exact(&mut body)?;
    let body = schema::parse(&body).map_err(|_| anyhow::anyhow!("Malformed SDK request"))?;
    let reply = r#"{"error":"invalid_input"}"#;
    write!(
        stream,
        "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
        reply.len()
    )?;
    example.verify(target, &body, auth.as_deref())
}

fn command(name: &str, dir: &Path, port: u16) -> Command {
    let mut cmd = Command::new(name);
    cmd.current_dir(dir)
        .stdin(Stdio::null())
        .env_clear()
        .env("PORT", port.to_string());
    for key in [
        "PATH",
        "HOME",
        "TMPDIR",
        "LUA_PATH",
        "LUA_CPATH",
        "CARGO_HOME",
        "RUSTUP_HOME",
        "GOPATH",
        "GOCACHE",
    ] {
        if let Some(value) = env::var_os(key) {
            cmd.env(key, value);
        }
    }
    cmd
}

fn execute(cmd: &mut Command, seconds: u64) -> Result<Vec<u8>> {
    let result = output(cmd, seconds)?;
    ensure!(
        result.status.success(),
        "{} failed during SDK example check",
        Path::new(cmd.get_program())
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
    );
    Ok(result.stdout)
}

fn bind(prefix: &str, suffix: &str) -> String {
    ["request_id", "secret", "proof", "period", "server_token"]
        .map(|name| format!("{prefix}{name}=\"{name}\"{suffix}\n"))
        .concat()
}

fn snippets(calls: &[Example], index: usize, before: &str, after: &str) -> String {
    calls
        .iter()
        .map(|e| format!("{before}{}{after}\n", e.sdk[index]))
        .collect()
}

fn typescript(sdk: &Path, dir: &Path, calls: &[Example], port: u16) -> Result<Command> {
    let path = dir.join("calls.mts");
    let index = serde_json::to_string(&sdk.join("index.ts"))?;
    let mut code = format!(
        r#"import {{ publicClient, playerClient, adminClient, serverClient, RpcError }} from {index};
const access=publicClient({port});
const player=playerClient({port},"a".repeat(64));
const admin=adminClient({port},"k".repeat(32));
const server=serverClient({port},"arena_"+"b".repeat(64));
"#
    );
    code.push_str(&bind("const ", ";"));
    code.push_str(&snippets(
        calls,
        1,
        "try {\n",
        r#"
 throw Error('unexpected success');
} catch(e) {
 if (!(e instanceof RpcError && e.status===400 && e.code==='invalid_input')) throw e;
}"#,
    ));
    fs::write(&path, code)?;
    execute(
        command("tsc", dir, port)
            .args([
                "--strict",
                "--noEmit",
                "--ignoreConfig",
                "--target",
                "es2022",
                "--module",
                "preserve",
                "--allowImportingTsExtensions",
            ])
            .arg(&path),
        180,
    )?;
    let mut cmd = command("node", dir, port);
    cmd.arg(path);
    Ok(cmd)
}

fn lua(sdk: &Path, dir: &Path, calls: &[Example], port: u16) -> Result<Command> {
    let path = dir.join("calls.lua");
    let mut code = format!(
        r#"local k=require("keldryon")
local access=assert(k.public({port}))
local player=assert(k.player({port},string.rep("a",64)))
local admin=assert(k.admin({port},string.rep("k",32)))
local server=assert(k.server({port},"arena_"..string.rep("b",64)))
"#
    );
    code.push_str(&bind("local ", ""));
    code.push_str(&snippets(
        calls,
        0,
        "do\n",
        "\nassert(not result and err.status==400 and err.code==\"invalid_input\")\nend",
    ));
    fs::write(&path, code)?;
    let mut cmd = command("lua", &sdk.join("lua"), port);
    cmd.arg(path);
    Ok(cmd)
}

fn go(sdk: &Path, dir: &Path, calls: &[Example], port: u16) -> Result<Command> {
    let path = dir.join("calls.go");
    let mut code = String::from(
        r#"package main
import ("context";"strings";"os";"strconv";"github.com/10kkyvl/keldryon/sdk/go")
func check(err error) {
  if e, ok:=err.(*keldryon.Error); !ok || e.Status!=400 || e.Code!="invalid_input" {panic("unexpected response")}
}
func main(){
  port,_:=strconv.Atoi(os.Getenv("PORT"))
  access,_:=keldryon.NewPublic(port)
  player,_:=keldryon.NewPlayer(port, strings.Repeat("a",64))
  admin,_:=keldryon.NewAdmin(port, strings.Repeat("k",32))
  server,_:=keldryon.NewServer(port, "arena_"+strings.Repeat("b",64))
  ctx:=context.Background()
"#,
    );
    code.push_str(&bind("var ", ""));
    code.push_str(&snippets(
        calls,
        2,
        "check(func() error {\n",
        "\nreturn nil\n}())",
    ));
    code.push_str("}\n");
    fs::write(&path, code)?;
    let mut cmd = command("go", &sdk.join("go"), port);
    cmd.arg("run").arg(path);
    Ok(cmd)
}

fn rust(sdk: &Path, dir: &Path, calls: &[Example], port: u16) -> Result<Command> {
    // Cargo examples share compiler flags and dependencies with the package.
    let base = sdk.join("rust");
    for name in ["Cargo.toml", "Cargo.lock"] {
        fs::copy(base.join(name), dir.join(name))?;
    }
    fs::create_dir(dir.join("src"))?;
    for entry in base.join("src").read_dir()? {
        let entry = entry?;
        ensure!(entry.file_type()?.is_file(), "Unexpected Rust SDK source");
        fs::copy(entry.path(), dir.join("src").join(entry.file_name()))?;
    }
    fs::create_dir(dir.join("examples"))?;
    let mut code = String::from(
        r#"#![allow(unused_variables)]
use keldryon_sdk::*;
fn check(response: Result<(), Error>){
  let e=response.unwrap_err(); assert_eq!((e.status,e.code),(400,"invalid_input"));
}
fn main()->Result<(),Error>{
 let port=std::env::var("PORT").unwrap().parse().unwrap();
 let access=PublicClient::new(port)?;
 let player=PlayerClient::new(port,&"a".repeat(64))?;
 let admin=AdminClient::new(port,&"k".repeat(32))?;
 let server=ServerClient::new(port,&format!("arena_{}","b".repeat(64)))?;
"#,
    );
    code.push_str(&bind("let ", ";"));
    code.push_str(&snippets(calls, 3, "check((||{\n", "\nOk(())})());"));
    code.push_str("Ok(())\n}\n");
    fs::write(dir.join("examples/calls.rs"), code)?;
    let mut cmd = command("cargo", &base, port);
    cmd.args([
        "run",
        "--quiet",
        "--locked",
        "--example",
        "calls",
        "--manifest-path",
    ])
    .arg(dir.join("Cargo.toml"));
    Ok(cmd)
}

fn godot(root: &Path, dir: &Path, calls: &[Example], port: u16, engine: &str) -> Result<Command> {
    let addon = "addons/keldryon";
    fs::create_dir_all(dir.join(addon))?;
    for name in [
        "client.gd",
        "guest.gd",
        "operations.gd",
        "rotation.gd",
        "arena.gd",
        "LICENSE",
    ] {
        let file = Path::new(addon).join(name);
        fs::write(dir.join(&file), super::read(&root.join(file))?)?;
    }
    fs::write(dir.join("project.godot"), "config_version=5\n")?;
    let mut lines = format!(
        r#"var port: int = {port}
var access := Client.new(port)
var player := Client.new(port, "player", "a".repeat(64))
var admin := Client.new(port, "admin", "k".repeat(32))
var server := Client.new(port, "server", "arena_"+"b".repeat(64))
for client in [access,player,admin,server]:
    root.add_child(client)
"#
    );
    lines.push_str(&bind("var ", ""));
    for example in calls {
        lines.push_str("for _once in 1:\n");
        for line in example.sdk[4].lines() {
            lines.push_str(&format!("    {line}\n"));
        }
        lines.push_str("    if result != {\"error\":\"invalid_input\",\"status\":400}:\n        quit(1)\n        return\n");
    }
    lines.push_str("quit()\n");
    let mut code = String::from(
        "extends SceneTree\nconst Client=preload(\"res://addons/keldryon/operations.gd\")\nfunc _initialize():\n    run.call_deferred()\nfunc run():\n",
    );
    for line in lines.lines() {
        code.push_str(&format!("    {line}\n"));
    }
    fs::write(dir.join("main.gd"), code)?;
    let executable = if Path::new(engine).components().count() > 1 {
        root.join(engine)
    } else {
        engine.into()
    };
    let mut cmd = command(
        executable.to_str().context("Invalid Godot path")?,
        dir,
        port,
    );
    cmd.arg("--headless")
        .arg("--path")
        .arg(dir)
        .args(["--script", "res://main.gd"]);
    Ok(cmd)
}

fn check(calls: &[Example], listener: TcpListener, mut cmd: Command) -> Result<()> {
    listener.set_nonblocking(true)?;
    thread::scope(|threads| -> Result<()> {
        let client = threads.spawn(move || execute(&mut cmd, 180));
        let mut count = 0;
        loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    let example = calls.get(count).context("Unexpected extra SDK request")?;
                    record(stream, example)?;
                    count += 1;
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    if client.is_finished() {
                        break;
                    }
                    thread::sleep(Duration::from_millis(2));
                }
                Err(e) => return Err(e.into()),
            }
        }
        client
            .join()
            .map_err(|_| anyhow::anyhow!("SDK client aborted"))??;
        ensure!(
            count == calls.len(),
            "SDK sent {count} requests for {} calls",
            calls.len()
        );
        Ok(())
    })
}

pub fn check_sdk(root: &Path, args: &[String]) -> Result<()> {
    let engine = match args {
        [] => None,
        [flag, path] if flag == "--engine" && !path.is_empty() => Some(path),
        _ => bail!("usage: cargo xtask check-sdk [--engine PATH]"),
    };
    let source = execute(
        Command::new("node")
            .args(["--input-type=module", "-e", CALLS])
            .current_dir(root.join("site")),
        45,
    )?;
    let calls: Vec<Example> = serde_json::from_slice(&source)?;
    let (_, ops) = schema::contracts(root)?;
    let mut seen = BTreeSet::new();
    for call in &calls {
        ensure!(
            ops.contains_key(&call.name)
                && seen.insert(&call.name)
                && call.role == schema::scope(&call.name),
            "Unexpected operation or role in published examples"
        );
    }
    ensure!(seen.len() == ops.len(), "Missing SDK examples");
    let sdk = root.join("sdk");
    let mut languages = vec!["ts", "lua", "go", "rust"];
    if engine.is_some() {
        languages.push("godot");
    }
    for lang in languages {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = listener.local_addr()?.port();
        let temp = tempfile::Builder::new().prefix("SDK calls ").tempdir()?;
        let dir = temp.path();
        let cmd = match lang {
            "ts" => typescript(&sdk, dir, &calls, port)?,
            "lua" => lua(&sdk, dir, &calls, port)?,
            "go" => go(&sdk, dir, &calls, port)?,
            "rust" => rust(&sdk, dir, &calls, port)?,
            "godot" => godot(root, dir, &calls, port, engine.unwrap())?,
            _ => unreachable!(),
        };
        check(&calls, listener, cmd).map_err(|e| anyhow::anyhow!("{lang}: {e}"))?;
        println!("{lang} {} SDK requests and typed errors OK", calls.len());
    }
    Ok(())
}
