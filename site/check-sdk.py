"""Compile and execute the actual SDK tabs against a loopback request recorder."""

import argparse
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
from textwrap import indent
from threading import Thread

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
from examples import environment, stage_godot

SITE = Path(__file__).parent.resolve()
SDK = SITE.parent / "sdk"

SAMPLE_CODE = """
import {methods} from './src/lib/server/content.js';
import {calls} from './src/lib/server/calls.js';
console.log(JSON.stringify(methods.map(m=>({name:m.name,...calls(m)}))));
"""
# Synthetic constants, unique for each role. Nothing is accepted or persisted.
TOKENS = {
    "public": "",
    "player": "a" * 64,
    "admin": "k" * 32,
    "server": "arena_" + "b" * 64,
}
VARIABLES = ("request_id", "secret", "proof", "period")


class Recorder(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def do_POST(self):
        self.connection.settimeout(5)
        length = int(self.headers["Content-Length"])
        if length > 16384:
            self.send_error(413)
            return
        value = json.loads(self.rfile.read(length))
        self.server.seen.append((self.path, value, self.headers.get("Authorization")))
        body = b'{"error":"invalid_input"}'
        self.send_response(400)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Content-Type", "application/json")
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(body)


def run(command, cwd, env):
    subprocess.run(command, cwd=cwd, env=env, check=True, timeout=180)


def check(methods, server, folder, lang, engine):
    port = server.server_port
    env = environment(port)
    server.seen = []

    def snippets(i, before, after):
        return "\n".join(before + method["sdk"][i] + after for method in methods)

    def bind(prefix, op="=", suffix=""):
        return "\n".join(f'{prefix}{v}{op}"{v}"{suffix}' for v in VARIABLES)

    if lang == "ts":
        path = folder / "calls.mts"
        path.write_text(
            f"""
import {{ publicClient, playerClient, adminClient, serverClient, RpcError }} from {json.dumps(str(SDK / "index.ts"))};
const access=publicClient({port});
const player=playerClient({port},"a".repeat(64));
const admin=adminClient({port},"k".repeat(32));
const server=serverClient({port},"arena_"+"b".repeat(64));
{bind("const ", suffix=";")}
"""
            + snippets(
                1,
                "try {\n",
                """
 throw Error('unexpected success');
} catch(e) {
 if (!(e instanceof RpcError && e.status===400 && e.code==='invalid_input')) throw e;
}""",
            )
        )
        run(
            [
                "tsc",
                "--strict",
                "--noEmit",
                "--ignoreConfig",
                "--target",
                "es2022",
                "--module",
                "preserve",
                "--allowImportingTsExtensions",
                str(path),
            ],
            folder,
            env,
        )
        run(["node", path], folder, env)
    elif lang == "lua":
        path = folder / "calls.lua"
        path.write_text(
            f"""
local k=require("keldryon")
local access=assert(k.public({port}))
local player=assert(k.player({port},string.rep("a",64)))
local admin=assert(k.admin({port},string.rep("k",32)))
local server=assert(k.server({port},"arena_"..string.rep("b",64)))
{bind("local ")}
"""
            + snippets(
                0,
                "do\n",
                '\nassert(not result and err.status==400 and err.code=="invalid_input")\nend',
            )
        )
        run(["lua", path], SDK / "lua", env)
    elif lang == "go":
        path = folder / "calls.go"
        path.write_text(
            """package main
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
"""
            + bind("var ")
            + "\n"
            + snippets(2, "check(func() error {\n", "\nreturn nil\n}())")
            + "\n}"
        )
        run(["go", "run", path], SDK / "go", env)
    elif lang == "rust":
        path = folder / "calls.rs"
        path.write_text(
            """#![allow(unused_variables)]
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
"""
            + bind("let ", suffix=";")
            + "\n"
            + snippets(3, "check((||{\n", "\nOk(())})());")
            + "\nOk(())\n}"
        )
        log = subprocess.check_output(
            ["cargo", "build", "--locked", "--message-format=json"],
            cwd=SDK / "rust",
            env=env,
            timeout=180,
        )
        library = next(
            Path(f)
            for line in log.splitlines()
            if (entry := json.loads(line)).get("target", {}).get("name")
            == "keldryon_sdk"
            for f in entry.get("filenames", [])
            if f.endswith(".rlib")
        )
        run(
            [
                "rustc",
                "--edition=2024",
                path,
                "--extern",
                f"keldryon_sdk={library}",
                "-L",
                f"dependency={library.parent / 'deps'}",
                "-o",
                folder / "calls",
            ],
            folder,
            env,
        )
        run([folder / "calls"], folder, env)
    else:
        lines = f"""
var port: int = {port}
var access := Client.new(port)
var player := Client.new(port, "player", "a".repeat(64))
var admin := Client.new(port, "admin", "k".repeat(32))
var server := Client.new(port, "server", "arena_"+"b".repeat(64))
for client in [access,player,admin,server]:
    root.add_child(client)
{bind("var ")}
"""
        for method in methods:
            lines += (
                "for _once in 1:\n"
                + indent(method["sdk"][4], "    ")
                + '\n    if result != {"error":"invalid_input","status":400}:\n        quit(1)\n        return\n'
            )
        code = """extends SceneTree
const Client=preload("res://operations.gd")
func _initialize():
    run.call_deferred()
func run():
""" + indent(lines + "quit()\n", "    ")
        run(stage_godot(folder, engine, code), folder, env)
    if len(server.seen) != len(methods):
        raise SystemExit(
            f"{lang} sent {len(server.seen)} requests for {len(methods)} calls"
        )
    for actual, method in zip(server.seen, methods):
        key = TOKENS[method["role"]]
        if actual != (
            "/v1/rpc/" + method["name"],
            method["values"],
            "Bearer " + key if key else None,
        ):
            raise SystemExit(f"{lang}: request drift at {method['name']}")
    print(lang, len(methods), "SDK requests and typed errors OK", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--engine", help="Also check GDScript using this Godot executable"
    )
    args = parser.parse_args()
    methods = json.loads(
        subprocess.check_output(
            ["node", "--input-type=module", "-e", SAMPLE_CODE], cwd=SITE, timeout=45
        )
    )
    with HTTPServer(("127.0.0.1", 0), Recorder) as server:
        worker = Thread(target=server.serve_forever)
        worker.start()
        try:
            for lang in ["ts", "lua", "go", "rust"] + (
                ["godot"] if args.engine else []
            ):
                with TemporaryDirectory(prefix="keldryon calls ") as folder:
                    check(methods, server, Path(folder), lang, args.engine)
        finally:
            server.shutdown()
            worker.join()
