"""HTTPS and WSS integration against two local workers and a disposable NGINX edge."""

import argparse
from contextlib import contextmanager
from functools import partial
import http.client
import http.server
import json
from pathlib import Path
import secrets
import shutil
import socket
import ssl
import subprocess
import sys
from tempfile import TemporaryDirectory
import threading
import time

import alpha
import arena
import edge_native
import examples
import gateway
import postgres
import projects
from scenarios.dispatch import start

IMAGE = "nginx:1.30.7-alpine"
SDK = alpha.ROOT / "sdk"


def issue(work, ca=False):
    def openssl(*args):
        subprocess.run(
            ["openssl", *args], cwd=work, check=True, capture_output=True, timeout=15
        )

    if ca:
        openssl(
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-days",
            "2",
            "-subj",
            "/CN=Loopback test CA",
            "-keyout",
            "ca.key",
            "-out",
            "ca.crt",
            "-addext",
            "basicConstraints=critical,CA:TRUE",
            "-addext",
            "keyUsage=critical,keyCertSign,cRLSign",
        )
    openssl(
        "req",
        "-newkey",
        "rsa:2048",
        "-nodes",
        "-subj",
        "/CN=localhost",
        "-keyout",
        "privkey.pem",
        "-out",
        "cert.csr",
    )
    (work / "extensions").write_text(
        "subjectAltName=DNS:localhost,DNS:play,IP:127.0.0.1\nauthorityKeyIdentifier=keyid,issuer\nsubjectKeyIdentifier=hash\nextendedKeyUsage=serverAuth\n"
    )
    openssl(
        "x509",
        "-req",
        "-in",
        "cert.csr",
        "-CA",
        "ca.crt",
        "-CAkey",
        "ca.key",
        "-CAcreateserial",
        "-out",
        "fullchain.pem",
        "-days",
        "1",
        "-extfile",
        "extensions",
    )

    live = work / "live"
    live.mkdir(exist_ok=True)
    for file in ("privkey.pem", "fullchain.pem"):
        shutil.copyfile(work / file, work / "pending")
        (work / "pending").replace(live / file)


def docker(*args, **kwargs):
    return subprocess.run(
        ["docker", *args], capture_output=True, check=True, timeout=45, **kwargs
    ).stdout


def free_port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def request(ctx, port, path, *, method="GET", token=None, body=b""):
    client = http.client.HTTPSConnection("127.0.0.1", port, context=ctx, timeout=4)
    headers = {"Content-Type": "application/json"}
    if token:
        headers["Authorization"] = "Bearer " + token
    try:
        client.request(method, path, body, headers)
        response = client.getresponse()
        return response.status, response.read(), client.sock
    finally:
        client.close()


def certificate(context, port):
    with socket.create_connection(("127.0.0.1", port), 3) as sock:
        with context.wrap_socket(sock, server_hostname="localhost") as encrypted:
            return encrypted.getpeercert()["serialNumber"]


def until(condition):
    end = time.monotonic() + 7
    while time.monotonic() < end:
        try:
            if condition():
                return
        except ssl.SSLCertVerificationError:
            raise
        except (OSError, http.client.HTTPException):
            pass
        time.sleep(0.05)
    raise TimeoutError("Gateway did not reach the expected state")


@contextmanager
def proxy(work, upstream, *, standalone=False):
    name = "keldryon-test-" + secrets.token_hex(6)
    host = sys.platform == "linux"
    listen = free_port()
    # Only the leaf key, certificate and the exact generated config enter NGINX.
    conf = gateway.render(
        upstream,
        listen=listen if host else 8443,
        bind="127.0.0.1" if host else "0.0.0.0",
        backend="127.0.0.1" if host else "host.docker.internal",
        standalone=standalone,
    )
    config = work / (name + ".conf")
    config.write_text(conf)
    net = ["--network=host"] if host else ["-p", f"127.0.0.1:{listen}:8443"]
    opts = [
        "run",
        "--rm",
        "--name",
        name,
        "-d",
        "--memory=64m",
        *net,
        "--entrypoint",
        "nginx",
        "-v",
        f"{config}:/etc/nginx/nginx.conf:ro",
    ]
    opts.extend(["-v", f"{work / 'live'}:/run/keldryon:ro"])
    docker(*opts, IMAGE, "-g", "daemon off;")
    try:
        context = ssl.create_default_context(cafile=str(work / "ca.crt"))
        until(lambda: certificate(context, listen))
        yield name, listen, context
    finally:
        docker("rm", "-f", name)


class Loss(http.server.BaseHTTPRequestHandler):
    """Forward an actual committed move, then close without its HTTP reply."""

    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def do_POST(self):
        op = self.path.removeprefix("/v1/rpc/")
        self.server.events.append(op)
        if op not in ("match.route", "match.move", "match.get"):
            self.send_error(404)
            return
        size = int(self.headers["Content-Length"])
        assert 0 < size <= 16384
        data = json.loads(self.rfile.read(size))
        response = self.server.call(op, data, self.headers["Authorization"][7:])
        if op == "match.move":
            self.server.commits.append(response)
            self.close_connection = True
            return
        wire = json.dumps(response).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(wire)))
        self.end_headers()
        self.wfile.write(wire)


@contextmanager
def fault(work, call):
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(work / "fullchain.pem", work / "privkey.pem")
    with http.server.HTTPServer(("127.0.0.1", 0), Loss) as server:
        server.socket = ctx.wrap_socket(server.socket, server_side=True)
        server.call = call
        server.events, server.commits = [], []
        thread = threading.Thread(target=server.serve_forever, args=(0.05,))
        thread.start()
        try:
            yield server
        finally:
            server.shutdown()
            thread.join(3)
            assert not thread.is_alive()


def route_test(name, client, port, a, b, register, good, bad, wrong):
    player, other = register(), register()
    token = player["token"]
    rules = dict(region="edge", turn_seconds=60, ruleset="sparks")
    assert a("queue.join", rules, token)["state"] == "queued"
    key = {"match_id": a("queue.join", rules, other["token"])["match_id"]}
    a("match.ready", dict(key, accept=True), token)
    old = a("match.route", key, token)
    assert old["owner"] == old["node"]
    until(lambda: a("match.route", key, token)["owner"] is None)
    assert (
        b("match.ready", dict(key, accept=True), other["token"])["state"] == "playing"
    )
    a("profile.put", dict(owner_id=player["id"], version=0, data={"level": 1}), token)
    route = a("match.route", key, token)
    assert (
        route["owner"]
        and route["node"] != route["owner"]
        and route["epoch"] == old["epoch"] + 1
    )
    cwd, cmd = client
    ca = str(good / "ca.crt")
    env = dict(
        examples.environment(port),
        NODE_EXTRA_CA_CERTS=ca,
        EDGE_CA=ca,
        NODE_A=route["node"],
        NODE_B=route["owner"],
        EDGE_A=f"https://localhost:{port}",
        EDGE_B=f"https://localhost:{bad.server_port}",
        EDGE_BAD=f"https://localhost:{wrong.server_port}",
        MATCH_ID=str(key["match_id"]),
    )
    bad.events.clear()
    bad.commits.clear()
    reply = subprocess.run(
        cmd,
        cwd=cwd,
        input=(player["name"] + " " + player["secret"] + "\n").encode(),
        env=env,
        capture_output=True,
        timeout=18,
    )
    lines = [
        line
        for line in reply.stdout.splitlines()
        if line and not line.startswith(b"Godot Engine ")
    ]
    if name == "godot":
        lines = [s for s in lines if not s.startswith(b"mbedtls error: ")]
    else:
        assert not reply.stderr, f"{name} emitted diagnostics"
    assert not wrong.events, "Client sent an HTTP request to an untrusted certificate"
    # Godot also emits its own expected TLS handshake diagnostic.
    assert not reply.returncode and lines == [b"edge=ok"], (
        f"{name} failed (exit {reply.returncode}, owner requests {len(bad.events)})"
    )
    assert bad.events.count("match.move") == 1 and len(bad.commits) == 1
    assert a("match.get", key, other["token"]) == bad.commits[0]
    assert bad.commits[0]["version"] == 1
    print(
        name,
        "HTTPS, WSS, untrusted certificate, unknown owner and lost reply OK",
        flush=True,
    )


def gateway_test(work, name, port, ctx, account, admin):
    canary = secrets.token_hex(32)
    for path, method in [
        ("/console/", "GET"),
        ("/metrics", "GET"),
        ("/healthz", "GET"),
        ("/readyz", "GET"),
        ("/v1/guest", "GET"),
        ("/v1/ws", "POST"),
        ("/v1/rpc/auth.me?x=1", "POST"),
        ("/v1/rpc/unknown.new", "POST"),
        *(
            ("/v1/rpc/" + op, "POST")
            for op in gateway.OPS
            if op.startswith(("admin.", "server."))
        ),
    ]:
        code, _, _ = request(ctx, port, path, method=method, token=admin, body=b"{}")
        assert code == 404, "Unexpected access through gateway"

    def rpc(op, data, token=None):
        status, body, _ = request(
            ctx,
            port,
            "/v1/rpc/" + op,
            method="POST",
            token=token,
            body=json.dumps(data).encode(),
        )
        assert status == 200, f"Gateway {op} returned {status}"
        return json.loads(body)

    login = rpc("auth.login", {k: account[k] for k in ("name", "secret")})
    key = {"owner_id": login["id"]}
    rpc("profile.put", dict(key, version=0, data={"proof": canary}), login["token"])
    assert rpc("profile.get", key, login["token"])["data"] == {"proof": canary}
    prior = certificate(ctx, port)
    issue(work)
    docker("exec", name, "nginx", "-t")
    docker("kill", "-s", "HUP", name)
    until(lambda: certificate(ctx, port) != prior)
    assert rpc("auth.me", {}, login["token"])["id"] == account["id"]
    logs = subprocess.run(
        ["docker", "logs", name], capture_output=True, check=True, timeout=10
    )
    assert all(
        v.encode() not in logs.stdout + logs.stderr
        for v in (canary, admin, login["token"], account["secret"])
    )
    print(
        "NGINX login, profile, private routes, certificate rotation and logs OK",
        flush=True,
    )


def container_client(work, name, port, **spec):
    # A separate client gets the public CA and test tickets, never the leaf key.
    opts = [
        "run",
        "--rm",
        "-i",
        "--memory=64m",
        "--read-only",
        "--user=65532:65532",
        "--cap-drop=ALL",
        "-v",
        f"{Path(__file__).with_name('edge_probe.py').resolve()}:/client.py:ro",
    ]
    data = dict(spec, ca=(work / "ca.crt").read_text())
    if sys.platform == "linux":
        data.update(host="127.0.0.1", port=port)
        opts.append("--network=host")
    else:
        data.update(host="play", port=8443)
        opts.extend(["--network", name])
    if sys.platform != "linux":
        docker("network", "create", "--internal", name)
    try:
        if sys.platform != "linux":
            docker("network", "connect", "--alias", "play", name, name)
        out = docker(
            *opts,
            "python:3.12-alpine",
            "python",
            "-B",
            "/client.py",
            input=json.dumps(data).encode(),
        )
        assert out.strip() == b"verified"
    finally:
        if sys.platform != "linux":
            docker("network", "disconnect", name, name)
            docker("network", "rm", name)


def dedicated(work, call, register, admin):
    key, tokens = start(call, register, "arena")
    issued = call("admin.allocate", dict(key, server="local"), admin)
    server = issued.pop("server_token")
    with arena.arena(assignment=issued) as (child, worker, tickets):
        assert call("server.started", key, server) == {"started": True}
        with proxy(work, worker, standalone=True) as (name, port, _):
            container_client(
                work, name, port, tickets=tickets, winner=issued["first_id"]
            )
        assert child.wait(3) == 0
        receipt = json.loads(child.stdout.readline(512))
        assert (
            receipt.pop("event") == "result"
            and receipt["winner_id"] == issued["first_id"]
        )
        assert call("server.result", receipt, server) == {"recorded": True}
        assert call("server.result", receipt, server) == {"recorded": False}
    assert [call("wallet.get", {}, t)["coins"] for t in tokens] == [10, 0]
    print("Separate client: standalone WSS, result and one reward OK", flush=True)


def installed(programs):
    with TemporaryDirectory(prefix="keldryon-install-edge-") as temp:
        postgres.disposable(partial(check, programs, Path(temp), full=False))


def check(programs, work, folder, root, env, *, full=True):
    _, _, project, _ = projects.provision(folder, root, env)
    game = project("first", projects.A)
    good, invalid = work / "trusted", work / "untrusted"
    for d in [good, invalid]:
        d.mkdir()
        issue(d, True)
    with alpha.start(game) as (api, a, register), alpha.start(game) as (_, b, _):
        account = register()
        with (
            proxy(good, api) as (name, port, ctx),
            fault(good, b) as cut,
            fault(invalid, b) as wrong,
        ):
            gateway_test(good, name, port, ctx, account, game["KELDRYON_ADMIN_TOKEN"])
            if full:
                container_client(good, name, port)
            for lang, program in programs.items():
                route_test(lang, program, port, a, b, register, good, cut, wrong)
        if full:
            dedicated(good, a, register, game["KELDRYON_ADMIN_TOKEN"])
        assert a("auth.me", {}, register()["token"])["id"] > 0
        print("Local API still available after gateway removal", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", required=True)
    parser.add_argument("--only", choices=["ts", "godot", "go", "lua", "rust"])
    args = parser.parse_args()
    docker("image", "inspect", IMAGE, "python:3.12-alpine")
    with TemporaryDirectory(prefix="keldryon-edge-") as temp:
        work = Path(temp)
        programs = {
            "ts": (SDK, ["node", "examples/edge.mts"]),
            "godot": (
                work,
                examples.stage_godot(
                    work, args.engine, (SDK / "examples/edge.gd").read_text()
                ),
            ),
        }
        if args.only not in programs:
            programs.update(edge_native.native_clients(work))
        if args.only:
            programs = {args.only: programs[args.only]}
        postgres.disposable(partial(check, programs, work))


if __name__ == "__main__":
    main()
