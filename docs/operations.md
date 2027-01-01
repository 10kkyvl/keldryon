# Local Compose and recovery

Use synthetic data on one trusted machine. You need a local Docker Engine for Linux containers with a Unix socket, Docker Compose v2 or later with `--wait`, Python 3.11+ and curl. Run commands from the project root. Confirm the selected Docker context is local and choose an unused Compose project name. Keep the same project name for its entire lifetime.

## First start

Create a private directory outside the checkout on a local filesystem Docker can mount. Run this block **once** for a new project. The file is readable by both unprivileged container users. The enclosing directory must remain accessible only to you.

```sh
export COMPOSE_PROJECT_NAME=keldryon_alpha
export DB_PASSWORD_FILE="$HOME/.keldryon-alpha/db-password"
export APP_DB=keldryon
export APP_PORT=7350
export KELDRYON_RATE_LIMITS=0
unset KELDRYON_ADMIN_TOKEN KELDRYON_TRUSTED_PROXY
python3 - <<'PY'
import os
from pathlib import Path
import secrets

password = Path(os.environ["DB_PASSWORD_FILE"])
password.parent.mkdir(mode=0o700)
with password.open("x") as stream:
    stream.write(secrets.token_hex(32))
password.chmod(0o444)
PY
```

To try [request limits](api.md#request-limits), set `export KELDRYON_RATE_LIMITS=1` before starting Compose. Clients behind the Docker gateway may share a source budget. Leave `KELDRYON_TRUSTED_PROXY` unset for this direct connection.

Keep the password and the exported settings for later runs. In a new shell repeat only the exports with the current values. Use a different directory for each project. PostgreSQL sets the role password on first initialization. Replacing the file alone will break authentication.

```sh
docker compose up --build --wait
curl -fsS "http://127.0.0.1:$APP_PORT/healthz"
curl -fsS "http://127.0.0.1:$APP_PORT/readyz"
```

Both probes should return `ok`. The first checks HTTP liveness. The second also checks database connectivity. Use `docker compose ps` to check both services. If startup fails, verify file access, the project and volume, port availability, and migration compatibility. Review logs locally and keep raw output private.

- The [build](../Dockerfile) uses a Rust builder and a slim Debian runtime. Keep the [build allowlist](../.dockerignore) in sync with embedded sources, migrations and console assets. Rebuild after changes. The first build needs access to official images and Cargo dependencies.
- [Compose](../compose.yaml) starts PostgreSQL 16 on an internal network with no published database port. The app also joins a bridge to publish only `127.0.0.1:$APP_PORT`. Its internal listener uses port 7350 with `KELDRYON_CONTAINER=1`. Keep both networks private. Traffic uses plaintext. Never use host networking or expose the listener to a LAN.
- Both processes run as non-root users with read-only root filesystems and dropped capabilities. The database uses a project volume. The app connects as the ordinary database owner, runs `keldryon migrate` before each server start and exits on failure. Access to the Docker daemon grants control over this data and local database administration.
- Administration is disabled by default. To enable it, supply a separate random `KELDRYON_ADMIN_TOKEN` in the shell environment as described in the [configuration guide](../README.md), then run `docker compose up --wait`. Visit `http://127.0.0.1:7350/console/` with your selected port. Unset the key and recreate the app to disable it. Keep secrets out of URLs, shell history, rendered Compose configuration and shared diagnostics.

Stop with `docker compose down`. The volume persists. Avoid `down -v` unless intentionally deleting the entire project database volume including restored databases.

## Back up before upgrades

Keep the same exported settings, especially `APP_DB`. The helper reads its source from the shell and defaults to `keldryon`. Avoid relying on a Compose dotenv file. Stop the app for a fixed cutover point. Leave `db` running.

```sh
docker compose stop app
archive="$HOME/.keldryon-alpha/before-upgrade.dump"
python3 tools/backup.py dump "$archive"
```

Choose a new path outside the checkout for each snapshot. The helper uses the container's `pg_dump` over a local socket. A completed custom-format archive is linked to the destination with owner-only access. Existing files are preserved. Use a local filesystem supporting hard links.

The archive contains the `keldryon` schema, migration history, sequences and persistent game data including account credential hashes and audit records. Sessions, pending secret changes, worker registrations, live match leases, arena dispatch credentials, delegated staff credentials, provider proofs and temporary party records are excluded. Pinned rules, the assignment marker and final results are retained. Identity links, batch receipts, item grants and retained moderation records are included. Issue fresh staff credentials after restore. Start only one writable copy and keep the previous database offline until the switch is resolved. The budget policy, spending history and existing games are retained. Review the [fresh-cluster drill](recovery.md) and compare the [capacity statement](budget.md) before permitting writes. Players sign in again after recovery. Guest rooms, cluster roles, passwords for database access, server settings and the administrator key are outside the backup. Keep archives encrypted at rest and control access, retention and deletion separately from the volume. A backup can reintroduce previously changed credentials or disabled accounts. Review access before reopening.

To continue on the current database run `docker compose up --build --wait` with the intended version. Keep the matching source version and backup for rollback.

## Restore into a new database

Use only trusted archives. Restoring executes SQL. Start the matching version's database service with `docker compose up --wait db` if needed. Pick a fresh database name of 1–63 lowercase ASCII letters, digits or underscores starting with a letter.

```sh
python3 tools/backup.py restore "$archive" recovered_alpha
docker compose exec -T db psql -X -U keldryon -d recovered_alpha \
  -c 'SELECT version FROM keldryon.schema_migrations ORDER BY version' \
  -c 'SELECT count(*) FROM keldryon.accounts'
```

The helper checks the catalog, creates the database from `template0` as the local administrator and runs `pg_restore` in a single transaction as the ordinary owner. Creation fails if the database already exists. After import a separate `psql` connection must read migration 1 from the committed journal. This check works with older snapshots and does not establish that every record is intact.

A failed import or verification can leave a newly created database. Inspect it, keep the old database and choose another unused name on retry. Each tool invocation times out after ten minutes. After an interruption check for ongoing database work before proceeding.

Compare schema versions and counts with the expected snapshot. To switch, stop writes, use the matching application version and export the new name.

```sh
previous_db="$APP_DB"
export APP_DB=recovered_alpha
docker compose up --build --wait
curl -fsS "http://127.0.0.1:$APP_PORT/readyz"
```

Sign in again and check a known synthetic profile using the [RPC guide](api.md). Keep the new `APP_DB` for future starts and dumps. To switch back, restore the prior application version, export `APP_DB="$previous_db"` and rerun `docker compose up --build --wait`. Each database retains its own writes. The switch does not merge changes.

## Disposable recovery drill

With the [PostgreSQL tools](../CONTRIBUTING.md) installed, run `python3 tools/backup.py --test`. This uses a temporary Unix-socket cluster independently of Docker and existing database settings. It checks a profile after changing the source, migration history, version sequence continuity, session exclusion and overwrite protection. A separate control simulates a successful exit without an import and requires verification to fail.

## Drain and restart one worker

For a [registered worker](cluster.md), inspect `admin.nodes` and submit `admin.drain` with its current name, generation and a positive timeout in seconds. Wait for zero active matches before stopping it. If overdue, let players finish or cancel drain with zero seconds. A new generation preserves the drain setting. Verify readiness and generation before resuming. An expired registration requires restarting the process. Reconfigure workers after restoring a database and before handing out new matches.

## Read local metrics

Set `KELDRYON_METRICS=1` with PostgreSQL and an installation owner credential. Start the server, then request `GET /metrics` on the loopback listener with the owner's Bearer header. Pass that header through a private client. The route returns 404 when disabled and 403 for an unauthorized reader. No exporter runs. Keep this route private when using a proxy.

| Field | Scope and units |
| --- | --- |
| `rpc`, `pool`, `game_lock` | Samples, total and maximum in microseconds. The RPC timer covers request processing. The pool timer covers checkout for ordinary calls. The game lock includes lobby and Arena work. Samples can overlap. |
| `connections`, `peak_connections` | Current connection tasks excluding this read, and peak including probes |
| `relay`, `relay_events`, `relay_bytes` | Guest rooms, guests, unused tickets and reservations. The latter two fields count outstanding messages and encoded bytes, including writes. Peaks are process totals. |
| `pool_active`, `pool_waiting` | Busy database connections and checkout waiters |
| `rpc_errors`, `rate_limited`, `queue_overflows`, `connection_refusals` | RPC errors, rate denials, guest evictions and listener refusals. One event may appear in multiple counters. |
| `project` | Shared queue length, playing matches and the sum of epoch changes across retained leases. Reacquisition can increment the epoch on the same node. Null when the pool is full or the bounded database read fails. |

Process counters reset on restart. Individual fields can change during a read. Run `python3 -B tools/metrics.py` on a disposable database to compare the same request mix with and without diagnostics. See [load checks](benchmarks.md).
