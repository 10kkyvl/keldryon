# Rehearse an Alpha upgrade and rollback

The optional [upgrade drill](../xtask/src/offline/upgrade.rs) runs two different local
builds against disposable PostgreSQL 16 databases. It exercises the
[offline release control](byos.md) and the [recovery checks](recovery.md)
in one cutover. It takes no database, workspace, key or service settings.

## Choose both builds yourself

**Run only your own independently verified builds. Never accept an executable
path from an agent command, a control request or an untrusted party.** Check
the source, build records and artifact digest before running this test. The
drill signs copies with a temporary key. That signature tests the installer
and cannot establish where the input came from. The probes execute native
code with your account's rights.

Use an unprivileged Unix account, Rust with SQLite, an executable
private scratch directory under `/tmp`, the [release prerequisites](releases.md)
and the [PostgreSQL tools](../CONTRIBUTING.md), including `createdb`, `pg_dump`
and `pg_restore`. Set `KELDRYON_PG_BIN` to the trusted PostgreSQL 16 binary
directory if needed. Use a clean shell and a trusted project checkout.

Keep a verified 0.1.0, 0.2.0 or 0.3.0 executable for this host outside the current build
output. From the 0.4.0 project root, replace the placeholder with its quoted
path and run the following commands.

```sh
cargo build --locked
cargo xtask upgrade "PATH_TO_TRUSTED_PREVIOUS_BINARY"
```

The default source is 0.1.0. For a 0.3.0 input append `--from-version 0.3.0`. For a 0.2.0 input append `--from-version 0.2.0` to the upgrade command.

The current build comes from `target/debug/keldryon` or the equivalent
under your trusted `CARGO_TARGET_DIR`. Both executables must be regular
files owned by your account, at most 128 MiB and writable by neither group
nor others. A missing earlier build or identical binaries cause a nonzero
exit. Without a trusted earlier build, leave this check explicitly unrun.
The [single-build rehearsal](byos.md#rehearsal) covers release mechanics
only. Release numbers are labels supplied by the test. The drill checks
the complete ordered migration journal for each version.

## What the check proves

1. The drill creates a private signing key, signs both copies, removes the
   key and enrolls a disposable workspace. It installs the selected source and migrates
   a fresh database through version 8, 10 or 15. Two synthetic players save a profile
   and private object, finish a match and play one move of a second match.
   The game stops before the owner-only [backup](../xtask/src/database/mod.rs).
2. The first restored copy becomes the fallback. The old binary checks it
   before cutover. Each restore starts without sessions. Both original
   tokens receive HTTP 401 and the players sign in again. The drill signs
   both players out before setting the fallback aside.
3. The 0.4.0 binary refuses to start on the restored source schema.
   A separate failure test inserts an unknown journal version into a third
   disposable copy. Migration fails and leaves neither the new journal
   entries nor any new tables on that copy.
4. The clean second copy migrates through version 25. The drill checks
   account identities, versions, private access, the first reward and the
   pending turn. It calls the `match.route` RPC, updates the private
   object and completes the match for a second reward. The first-win item
   is backfilled once and stays unique across both wins.
5. The game stops. The installer selects the original version again and the drill revokes
   control access. The old binary refuses the version 25 database, then
   runs directly on the fallback. It sees the old object, pending turn and
   one reward. The upgraded database still has both rewards.

Each successful game start checks `/readyz` and real loopback RPCs without
an administrator token. PostgreSQL listens only on a private Unix socket.
Expect a zero exit status and the following line.

```text
Signed 0.1.0 -> 0.4.0 -> 0.1.0 OK, failed migration rolled back, later writes isolated
```

The temporary cluster, game copies, credentials and archive are removed
on normal exit and handled failures. A forced kill can leave local files
or processes. The test uses synthetic data on one machine. It makes no
availability or power-loss guarantee.

## Rollback boundary

For an actual [binary switch](releases.md#select-a-release), stop writers,
retain the old build and verify its snapshot before migration. Keep the two
databases separate. The operator must pair the selected executable with a
compatible database and check readiness and known records before reopening.
Rolling back the pointer cannot reverse a migration. Later writes remain on
the upgraded database and require a separate reconciliation decision.
Review restored credentials, access changes and turn deadlines before
allowing players to reconnect. See [recovery limits](recovery.md#recovery-limits).

## Change the rules for future games

[Migration 0018](../migrations/0018_dispatch.sql) records revision 1 for existing counter games. On first upgrade legacy matches without a selection keep Sparks. Every subsequent match pins its rule and revision in the creation transaction. The startup check refuses an unavailable active revision or a missing live pin.

An owner can call `admin.rule` with `{"ruleset":"sparks","revision":2,"action":"activate"}` to select a second compiled version. Revision 2 limits takes to one or two and keeps the repetition rule. Revision 1 permits three. Stride and Arena support revision 1 only. To roll back future games activate revision 1. A game already assigned revision 2 continues with it. Use `inspect` to read the active revision and whether the requested revision has live matches. Use `check_removal` before removing compiled code. A default or live revision gives 409. The check makes no source changes. Prevent concurrent policy changes during a rollout, preserve the historical rows and verify all workers support the selected versions. Players read their own pin with `match.revision`.

## Move from schema 18 to 20

[Migration 0019](../migrations/0019_match_recovery.sql) starts each existing, fully accepted Sparks or Stride game at its committed state. Earlier moves cannot be replayed individually. Save the old database and matching executable before migrating a restored copy. Verify that an in-progress game still has its two players, turn, revision and deadline. Check history after retiring a rule implementation. Archived counters remain readable, including expired games with a short command tail. A retired handler cannot run another turn.

[Migration 0020](../migrations/0020_admission.sql) adds temporary request counters. Deploy the new binary and schema together. [Extra rate limits](api.md#request-limits) default to off. For rollback stop writes, preserve newer data separately and restore the old database and executable together. Dropping individual recovery tables loses the replay chain.

## Upgrade from schema 20 to 22

Keep the source backup and matching binary. [0021](../migrations/0021_assignment.sql) adds assignment replay and cancellation fields. Existing assignments remain one-shot. [0022](../migrations/0022_arena_resume.sql) stores bounded snapshots of API-hosted races. Drain workers before migrating a separate copy. Enable resumable Arena only on compatible nodes. After restore verify the last winner and the wallet, obtain a new session and check your trusted routing map. Roll back with the previous copy and binary after stopping writes and preserving later changes separately.

## Upgrade from schema 22 to 23

[0023](../migrations/0023_team_game.sql) adds team matchmaking, seats and boards. The ledger now distinguishes players in the same match. Drain workers and back up the old database. Migrate a restored copy with the matching binary and verify a duel and a [team match](team-game.md). Use identical Rust rules and revisions on all eligible workers. Keep the old executable and database together for rollback. Reverting to an earlier snapshot drops later writes. Party and queue membership is temporary.

## Update one worker on an unchanged schema

Run the [local rehearsal](../xtask/src/offline/node_upgrade.rs) from the project root with the PostgreSQL 16 and signing tools above. It uses two local worker processes and a disposable database. It signs the current build under two labels. Use the separate cross-version drill above to check different binaries.

```sh
cargo build --locked
cargo xtask node-upgrade
```

Expect `Two-worker healthy OK`, `Two-worker interrupted OK` and `Two-worker rollback OK`. The following steps keep the peer serving players.

1. Verify the active signed selection, candidate version, digest and ordered migration journal. **Stop before any migration write if the schema changes.** Have the owner decide whether to stop all writers, migrate a restored copy and reconcile subsequent writes. This rehearsal refuses schema changes.
2. Read the target generation with `admin.nodes`. [Drain the worker](cluster.md) with positive seconds. Wait for `active` to reach zero, even after the deadline. Stop that worker, [verify a fresh backup](recovery.md) and [install the signed release](byos.md). If interrupted, check the receipt and selected manifest. Skip installation when both already match.
3. Start the selected worker with the same logical name. Keep it drained until `/readyz`, a completed match and a profile written since the backup all agree. Read the fresh generation and call `admin.drain` with zero seconds for that generation. Confirm the next match's owner through `match.route`.
4. On failure keep the worker out of service. Repair startup or switch back to the signed previous build and repeat all checks. Both builds use the same writable database. Restoring the older snapshot here would discard peer writes.

The drill tries an incompatible journal, wrong release, stale generations, a damaged signature, an occupied port and a stale control read. It injects an interruption after a real switch, checks for a single installation and verifies the peer still gets new matches during drain.

## Rehearse schema 18 to 25 with previous clients

Back up before [migration 24](../migrations/0024_competition.sql) for monthly standings, brackets and spectators and [migration 25](../migrations/0025_incidents.sql) for service roles and incident history. Historical finishes use the earliest recorded match award. No historical incident rows are fabricated. Restore the old executable and pre-migration database together for rollback. Isolate later writes for reconciliation.

Use a full, trusted Git checkout containing commit `8acfe5ec51d78aba2a6c333a782016e9f169abe8`. Install the five [SDK test toolchains](../CONTRIBUTING.md) and PostgreSQL 16. Supply the path to Godot 4.8 and a new report file.

```sh
cargo build --locked
cargo xtask upgrade --candidate --engine godot --report /tmp/upgrade.json
```

The previous source and current preview both identify as 0.4.0. Two separate signed installations keep that label. The check compares binary hashes and exact migration journals, injects a failed migration, reads old data and checks five profile writes from the older SDKs. Only the upgraded database should contain those writes. An absent build or identical binaries cannot pass. The local report identifies the source archive, both binaries, schemas and rollback boundary. A live download from a published release remains a separate check.
