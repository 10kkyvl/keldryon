"""Run a real local OIDC flow with temporary Keycloak, Chromium and PostgreSQL 16."""

import http.client
import json
import os
import secrets
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path

import alpha
import backup
import postgres

IMAGE = "quay.io/keycloak/keycloak:26.8.4"


def local_docker(root, env):
    docker = shutil.which("docker")
    if not docker:
        raise SystemExit("A local Docker Engine is required")
    # Resolve only the active Unix socket, never inherit registry credentials.
    host = (
        os.environ.get("DOCKER_HOST")
        or subprocess.check_output(
            [
                docker,
                "context",
                "inspect",
                "--format",
                '{{(index .Endpoints "docker").Host}}',
            ],
            timeout=10,
        )
        .decode()
        .strip()
    )
    if not host.startswith("unix:///") or not Path(host[7:]).is_socket():
        raise SystemExit("Select a local Docker Unix socket")
    config = root / "docker"
    config.mkdir()

    def run(*args, timeout=30):
        return (
            subprocess.run(
                [docker, *args],
                cwd=root,
                env=dict(env, DOCKER_CONFIG=str(config), DOCKER_HOST=host),
                check=True,
                capture_output=True,
                timeout=timeout,
            )
            .stdout.decode()
            .strip()
        )

    return run


@contextmanager
def provider(root, env, callback, client_secret, password):
    run = local_docker(root, env)
    realm = {
        "realm": "fixture",
        "enabled": True,
        "sslRequired": "none",
        "loginWithEmailAllowed": False,
        "duplicateEmailsAllowed": True,
        "clients": [
            {
                "clientId": "game",
                "secret": client_secret,
                "protocol": "openid-connect",
                "publicClient": False,
                "consentRequired": True,
                "standardFlowEnabled": True,
                "directAccessGrantsEnabled": False,
                "redirectUris": [callback],
                "attributes": {"pkce.code.challenge.method": "S256"},
            }
        ],
        "users": [
            {
                "username": user,
                "enabled": True,
                "email": "same@example.invalid",
                "emailVerified": True,
                "firstName": "Same",
                "lastName": "Name",
                "credentials": [
                    {"type": "password", "value": password, "temporary": False}
                ],
            }
            for user in ("first", "second")
        ],
    }
    fixture = root / "fixture-realm.json"
    fixture.write_text(json.dumps(realm))
    # The temporary parent is private. Only the file is mounted into Keycloak.
    fixture.chmod(0o644)
    name = "keldryon-oidc-" + secrets.token_hex(8)
    if not run("image", "ls", "--quiet", IMAGE):
        run("pull", IMAGE, timeout=300)
    # Docker internal-only networks cannot publish a loopback port. Use a
    # dedicated bridge without IP masquerading or inter-container connections.
    network = run(
        "network",
        "create",
        "--driver",
        "bridge",
        "--opt",
        "com.docker.network.bridge.enable_icc=false",
        "--opt",
        "com.docker.network.bridge.enable_ip_masquerade=false",
        name,
    )
    try:
        container = run(
            "run",
            "--detach",
            "--rm",
            "--pull",
            "never",
            "--name",
            name,
            "--network",
            network,
            "--publish",
            "127.0.0.1::8080",
            "--log-driver",
            "none",
            "--mount",
            f"type=bind,src={fixture},dst=/opt/keycloak/data/import/fixture-realm.json,readonly",
            IMAGE,
            "start-dev",
            "--import-realm",
        )
        try:
            host, value = run("port", container, "8080/tcp").split(":")
            assert host == "127.0.0.1"
            port = int(value)
            deadline = time.monotonic() + 90
            while True:
                if time.monotonic() >= deadline:
                    raise SystemExit("Keycloak did not become ready")
                conn = http.client.HTTPConnection(host, port, timeout=2)
                try:
                    conn.request(
                        "GET", "/realms/fixture/.well-known/openid-configuration"
                    )
                    if conn.getresponse().status == 200:
                        break
                except (OSError, http.client.HTTPException):
                    pass
                finally:
                    conn.close()
                time.sleep(0.5)
            yield f"http://{host}:{port}/realms/fixture"
        finally:
            if run("ps", "-aq", "--filter", f"id={container}"):
                run("rm", "-f", container)
    finally:
        run("network", "rm", network)
        fixture.unlink()


def install(root, env):
    node, npm = shutil.which("node"), shutil.which("npm")
    if not node or not npm:
        raise SystemExit("Node and npm required")
    for file in ("package.json", "package-lock.json", "bridge.mjs"):
        shutil.copy(alpha.ROOT / "examples" / "oidc" / file, root)
    shutil.copy(alpha.ROOT / "tools/scenarios/oidc.cjs", root)
    env = dict(env, PATH=os.path.dirname(node) + os.pathsep + env["PATH"])
    subprocess.run(
        [
            npm,
            "ci",
            "--ignore-scripts",
            "--no-audit",
            "--no-fund",
            "--registry=https://registry.npmjs.org",
            "--userconfig",
            str(root / "user.npmrc"),
            "--globalconfig",
            str(root / "global.npmrc"),
        ],
        cwd=root,
        env=env,
        capture_output=True,
        check=True,
        timeout=120,
    )
    for key in ("NODE_PATH", "CHROMIUM_EXECUTABLE", "PLAYWRIGHT_BROWSERS_PATH"):
        if key in os.environ:
            env[key] = os.environ[key]
    return node, env


def suite(folder, root, env):
    _, sql = backup.local_clients(folder, root, env)
    assert int(sql("postgres", "SHOW server_version_num", "bootstrap")) // 10000 == 16
    node, node_env = install(root, env)
    owner, secret, password = (secrets.token_hex(32) for _ in range(3))
    game = dict(
        env,
        KELDRYON_PORT="0",
        KELDRYON_HOST="127.0.0.1",
        KELDRYON_ADMIN_TOKEN=owner,
        KELDRYON_DATABASE_URL=f"host={root} port={postgres.PORT} dbname=postgres user=bootstrap",
    )
    subprocess.run(
        [alpha.BINARY, "migrate"], env=game, capture_output=True, check=True, timeout=20
    )
    with alpha.start(game) as (port, call, register), socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        callback = f"http://127.0.0.1:{listener.getsockname()[1]}/callback"
        grant = call("admin.grant", {"role": "identity"}, owner)
        account = register()
        profile = {"owner_id": account["id"]}
        saved = call(
            "profile.put", dict(profile, version=0, data={"stage": 3}), account["token"]
        )

        with provider(root, env, callback, secret, password) as issuer:
            print("Keycloak 26.8.4 ready on loopback", flush=True)
            config = dict(
                issuer=issuer,
                clientId="game",
                clientSecret=secret,
                redirectUri=callback,
                gameOrigin=f"http://127.0.0.1:{port}",
                identityToken=grant["token"],
            )

            def attempt(test, user="first", target=None):
                with tempfile.TemporaryFile(dir=root) as result:
                    data = dict(
                        fd=listener.fileno(),
                        output=result.fileno(),
                        config=config,
                        user=user,
                        password=password,
                        test=test,
                        target=target,
                    )
                    p = subprocess.run(
                        [node, "oidc.cjs"],
                        cwd=root,
                        env=node_env,
                        pass_fds=(listener.fileno(), result.fileno()),
                        capture_output=True,
                        input=json.dumps(data).encode(),
                        timeout=35,
                    )
                    if p.returncode:
                        message = p.stderr.decode().strip().split()
                        step = (
                            message[-1]
                            if message and message[-1].isdigit()
                            else "setup"
                        )
                        raise SystemExit(f"OIDC {test} failed at fixture line {step}")
                    assert not p.stdout and not p.stderr
                    result.seek(0)
                    output = result.read()
                if test in ("cancel", "refusal", "unlinked"):
                    assert not output
                    return
                offered = json.loads(output)
                assert offered["provider"] == "studio"
                return {key: offered[key] for key in ("provider", "proof")}

            def counts():
                return sql(
                    "postgres",
                    """SELECT (SELECT count(*) FROM keldryon.identity_links),
                              (SELECT count(*) FROM keldryon.sessions),
                              (SELECT count(*) FROM keldryon.studio_identity_proofs)""",
                    "bootstrap",
                )

            for failure in ("refusal", "cancel"):
                attempt(failure)
                assert counts() == b"0|1|0"
                assert call("profile.get", profile, account["token"]) == saved
            assert not call("auth.identities", {}, account["token"])["links"]
            proof = attempt("link", target=account["id"])
            link = call(
                "auth.link", dict(proof, secret=account["secret"]), account["token"]
            )
            assert call("auth.identities", {}, account["token"])["links"] == [link]
            assert call("profile.get", profile, account["token"]) == saved
            call("auth.logout", {}, account["token"])
            attempt("unlinked", user="second")
            assert counts() == b"1|0|0"
            fresh = attempt("login")
            login = call("auth.login_external", fresh)
            assert login["id"] == account["id"]
            assert call("profile.get", profile, login["token"]) == saved
            call("auth.login_external", fresh, status=401)
            assert counts() == b"1|1|0"
            expired = attempt("login")
            print(
                "OIDC denial, cancellation, distinct subjects, link, login and replay OK",
                flush=True,
            )
        local = call("auth.login", dict(name=account["name"], secret=account["secret"]))
        assert local["id"] == account["id"]
        assert call("profile.get", profile, local["token"]) == saved
        print("Waiting for the one-minute studio proof to expire", flush=True)
        time.sleep(61)
        call("auth.login_external", expired, status=401)
        assert (
            sql(
                "postgres",
                "SELECT count(*) FROM keldryon.studio_identity_proofs WHERE expires_at<=clock_timestamp()",
                "bootstrap",
            )
            == b"1"
        )
        assert len(call("auth.sessions", {}, local["token"])["sessions"]) == 2
        assert call("admin.revoke_staff", {"id": grant["id"]}, owner)["changed"]
        print(
            "Keycloak stopped, local login, saved profile and expired proof rejection OK"
        )


if __name__ == "__main__":
    if not __debug__ or len(sys.argv) != 1:
        raise SystemExit("Run python3 -B tools/oidc.py without optimization")
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    postgres.disposable(suite)
