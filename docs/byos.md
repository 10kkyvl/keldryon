# Offline release control for a studio-owned host

[byos.py](../tools/byos.py) handles one local request and exits. It can verify the selected build, install a staged signed build or select the previous build. The game runs directly from the selected executable. There is no control server, remote shell, scheduled task or dependency on a panel.

Use Python 3.11+ with SQLite, a dedicated unprivileged Unix account, a trusted private parent directory and the [offline release prerequisites](releases.md). Keep the workspace outside the source tree and off shared storage. Do not grant this account administrative rights, access to container sockets, personal files or game database credentials. Run with a clean environment and trusted Python modules. The signed executable runs with the account's rights during probes. The signature authorizes native code. This tool provides no sandbox against a compromised signer or account.

## Enroll once

Authenticate the public key independently. Prepare approved bundles as described in [offline binary updates](releases.md). Set `base` to the trusted parent directory containing `release-public.pem` and the incoming `keldryon-1.0.0` and `keldryon-1.1.0` directories. Keep the signing key off this machine. Run the following from the project root, checking each command before proceeding.

```sh
umask 077
workspace="$base/studio"
python3 -B tools/byos.py enroll "$workspace" "$base/release-public.pem"
```

Enrollment creates a new directory (0700), initializes `node` with the pinned public key and creates `bundles` (0700). An existing workspace is refused, including after revocation. After interrupted enrollment, inspect and retire the incomplete directory. Use a fresh location for a new enrollment.

The only plaintext credential issued is `access.token` (0400), a random 32-byte bearer token encoded as 64 lowercase hex characters and LF. Protect this file and any copies. Never put the token in arguments, environment variables, JSON, history or logs. The control database stores a SHA-256 digest for verification using constant-time comparison. The game, player accounts and administrative console use separate credentials.

## Submit a request

The trusted operator selects the workspace, stages only approved releases and controls the CLI. A request supplies only bytes on standard input. Anyone with the account's filesystem or shell access could bypass this interface, replace state or use the underlying installer directly. Never delegate shell access or allow a requester to set command arguments, workspace paths, Python modules, environment or staging contents.

```sh
cp -R "$base/keldryon-1.0.0" "$workspace/bundles/1.0.0"
cp -R "$base/keldryon-1.1.0" "$workspace/bundles/1.1.0"
chmod 700 "$workspace/bundles/1.0.0" "$workspace/bundles/1.1.0"

studio_release_request() {
    { cat "$workspace/access.token" && printf '%s\n' "$1"; } |
        python3 -B tools/byos.py request "$workspace"
}

studio_release_request '{"op":"status","request_id":"inspect-01"}'
studio_release_request '{"op":"install","version":"1.0.0","request_id":"install-01"}'
```

Send the token line followed by one UTF-8 JSON object and EOF. The combined limit is 4096 bytes. Terminal input is refused. Keep the pipe private. The helper above accepts only non-secret JSON. Use a fresh `request_id` of 1–64 ASCII letters, digits, underscores or hyphens for every operation. Prefer random identifiers without personal information. Duplicate fields, extra fields and unknown operations are rejected.

| Operation | Required fields | Result |
| --- | --- | --- |
| `status` | `op`, `request_id` | Verify and report the selected and previous version labels |
| `install` | `op`, `request_id`, `version` | Select only `bundles/X.Y.Z` above the installation's highest version |
| `rollback` | `op`, `request_id`, `version` | Select only the exact previous version, consuming the rollback target |

Every successful request prints JSON with `current` and `previous`, each a version string or null. The version is an operator-assigned release label with three decimal components of one to nine digits each. Only zero itself may begin with zero. The installer verifies the manifest and signature, exercises the binary using loopback and switches the pointer atomically. It leaves existing game processes and databases alone.

Stop the game and writes before upgrading or rolling back. Verify backups, schema compatibility and the [cutover procedure](releases.md). The following example first upgrades and then reverts the binary.

```sh
studio_release_request '{"op":"install","version":"1.1.0","request_id":"install-02"}'
studio_release_request '{"op":"status","request_id":"inspect-02"}'
studio_release_request '{"op":"rollback","version":"1.0.0","request_id":"rollback-01"}'
```

## Failures and audit

An exclusive nonblocking workspace lock serializes authorization, execution and revocation. A busy invocation fails before authorization. Retry after the other operation finishes. Unsafe permissions, unavailable state or a failed audit write also cause a nonzero exit. Failures before safe database access cannot be recorded there.

The private `control.sqlite3` file (0600) stores the credential digest and an `audit` table. The table records Unix seconds, outcome and, for recognized authenticated commands, operation, release label if any and a SHA-256 digest of the request ID. Authentication and parsing failures store only time and outcome. Inspect the history as the owner while idle.

```sh
python3 -B - "$workspace/control.sqlite3" <<'PY'
from pathlib import Path
import sqlite3, sys
db = sqlite3.connect(Path(sys.argv[1]).absolute().as_uri() + "?mode=ro", uri=True)
for row in db.execute("SELECT ts, outcome, op, version, hex(request) FROM audit ORDER BY rowid"):
    print(*row)
db.close()
PY
```

- `enrolled` and `revoked` record local owner actions. `unauthorized`, `invalid` and `replay` record refusals.
- `accepted` durably consumes the ID before dispatch. Reuse for any operation, even after failure or interruption, is refused. `completed` and `failed` record the observed result. A crash may leave only `accepted`. A sync failure can occur after a switch.
- On unclear results, inspect the audit and issue `status` with a **new** ID before deciding whether another action is appropriate. Review the installer's receipts. Never infer the selected version from a failed command alone.
- History and replay protection last for the workspace lifetime. Budget space for the growing audit and retained releases. Keep the database private and intact. Replacing it with an older copy can re-enable a revoked token or a consumed ID. Retire the workspace and securely manage copies under the studio's retention policy.

## Revoke and continue independently

The local account owner can revoke even after losing the token. Revocation clears the digest before removing the handoff file. Removing the file alone leaves other copies valid. Retry a busy revocation until it succeeds. It cannot interrupt a request already holding the lock.

```sh
python3 -B tools/byos.py revoke "$workspace"
python3 -B tools/releases.py status "$workspace/node"
"$workspace/node/current/keldryon" demo
```

The owner can start `"$workspace/node/current/keldryon"` directly or continue with [manual signed releases](releases.md) using `"$workspace/node"`. Keep the installation intact while in use. For persistent games, [transfer and verify the database separately](recovery.md). Binary rollback does not undo migrations.

## Rehearsal

```sh
cargo build --locked
python3 -B tools/byos.py --test
```

The drill signs two labels for the same debug build using disposable keys. It checks real CLI invocations, permission and command denials, tampering, replay, audit, rollback and direct loopback startup after revocation. It simulates a privileged identity and an interruption after a real switch before completion is recorded. It does not test power loss, cross-version compatibility or a remote service.

## Keep playing without the panel

Revoke the handoff as above before operating independently. Keep the signed installation, private database access and [verified backups](recovery.md) under studio control. Run the game directly. The game account handles game data, the release account selects signed builds. Keep their permissions separate.

When the panel returns, discard queued commands. As the owner, compare the panel's last known release labels before considering any change. Here the panel expected `1.0.0` and no rollback target. If it expected one, supply its label with `--previous`.

```sh
python3 -B tools/byos.py compare "$workspace" 1.0.0
```

After a local update to `1.1.0` with `1.0.0` available for rollback, expect `{"differences": ["current", "previous"]}`. Only changed field names appear. An empty list means both labels agree. Review any differences privately using `releases.py status`. The comparison requires revoked access. It keeps that access revoked and never dispatches commands. To delegate again, start with a fresh enrollment and a newly reviewed plan.

With the build above and [PostgreSQL 16 tools](../CONTRIBUTING.md), rehearse the outage.

```sh
python3 -B tools/byos.py --offline-test
```

Expect `Offline operation OK`. The local drill runs a match after revocation, performs a signed owner update, restarts, restores a backup and restarts again. New sign-ins can finish another game for a total of 20 coins and 2 points. A stale rollback is refused. Both release labels use the same executable. The drill simulates the returning panel locally, with no external service or measured outage duration.

## Replace one worker

Use the [two-worker rehearsal](upgrade.md#update-one-worker-on-an-unchanged-schema) for a compatible release. Keep the peer running. Inspect the signed selection and exact schema first. Drain the target, let its current match finish and stop it. Verify a fresh backup before switching. After an interruption, inspect `releases.py status`, the receipt and manifest before retrying. If the intended build is already selected, continue with startup checks.

A failed startup must leave the worker drained. Correct the problem or [select the previous signed release](releases.md) on the same compatible database. Check readiness and read a known result and the latest save before resuming the current generation. Keep the existing database so the peer's writes survive.
