"""Exercise staff permissions in headless Chromium on a fresh local database."""

import json
import secrets
import subprocess
import sys

import alpha
import backup
import postgres


def suite(folder, root, env):
    owner = secrets.token_hex(32)
    server = dict(
        env,
        KELDRYON_HOST="127.0.0.1",
        KELDRYON_PORT="0",
        KELDRYON_DATABASE_URL=f"host={root} port={postgres.PORT} dbname=postgres user=bootstrap",
        KELDRYON_ADMIN_TOKEN=owner,
    )
    subprocess.run(
        [alpha.BINARY, "migrate"],
        env=server,
        capture_output=True,
        check=True,
        timeout=20,
    )
    with alpha.start(server) as (port, call, register):
        _, sql = backup.local_clients(folder, root, env)
        target = register()["id"]
        for i in range(26):
            call("admin.access", {"id": target, "disabled": i % 2 == 0}, owner)
        expected = json.loads(
            sql(
                "postgres",
                "SELECT json_agg(i ORDER BY id DESC) FROM keldryon.incidents i WHERE action='admin.access'",
                "bootstrap",
            )
        )
        assert len(expected) == 52
        a, b = register(), register()
        actor, reader = a["token"], b["token"]
        call("friend.request", {"player_id": b["id"]}, actor)
        call("friend.accept", {"player_id": a["id"]}, reader)
        group = call("group.create", {"name": "Test"}, actor)
        call("group.invite", {**group, "player_id": b["id"]}, actor)
        call("group.accept", group, reader)
        message = call("chat.send", {**group, "text": "<b>synthetic</b>"}, actor)
        call("chat.report", {**group, "message_id": message["id"]}, reader)
        subprocess.run(
            ["node", "tools/scenarios/console_roles.cjs", str(port)],
            input=json.dumps(
                {"key": owner, "player": a["name"], "expected": expected}
            ).encode(),
            cwd=alpha.ROOT,
            check=True,
            timeout=50,
        )
        call("auth.me", {}, actor, status=401)
        assert call("chat.list", group, reader)["messages"] == []
        assert call("admin.staff", {}, owner)["staff"] == []
        assert call("admin.budget", {}, owner)["cap_cents"] == 1000
        print(
            "Console roles, revocation, report removal, budget and incident downloads OK"
        )


if __name__ == "__main__":
    if not __debug__ or len(sys.argv) != 1:
        raise SystemExit("Run python3 tools/console_roles.py without optimization")
    postgres.disposable(suite)
