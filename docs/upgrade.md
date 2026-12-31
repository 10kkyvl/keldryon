# Rehearse an Alpha upgrade and rollback

The optional [upgrade drill](../tools/upgrade.py) runs two different local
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

Use an unprivileged Unix account, Python 3.11+ with SQLite, an executable
private scratch directory under `/tmp`, the [release prerequisites](releases.md)
and the [PostgreSQL tools](../CONTRIBUTING.md), including `createdb`, `pg_dump`
and `pg_restore`. Set `KELDRYON_PG_BIN` to the trusted PostgreSQL 16 binary
directory if needed. Use a clean shell and a trusted project checkout.

Keep a verified 0.1.0, 0.2.0 or 0.3.0 executable for this host outside the current build
output. From the 0.4.0 project root, replace the placeholder with its quoted
path and run the following commands.

```sh
cargo build --locked
python3 -B tools/upgrade.py "PATH_TO_TRUSTED_PREVIOUS_BINARY"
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
   The game stops before the owner-only [backup](../tools/backup.py).
2. The first restored copy becomes the fallback. The old binary checks it
   before cutover. Each restore starts without sessions. Both original
   tokens receive HTTP 401 and the players sign in again. The drill signs
   both players out before setting the fallback aside.
3. The 0.4.0 binary refuses to start on the restored source schema.
   A separate failure test inserts an unknown journal version into a third
   disposable copy. Migration fails and leaves neither the new journal
   entries nor any new tables on that copy.
4. The clean second copy migrates through version 18. The drill checks
   account identities, versions, private access, the first reward and the
   pending turn. It calls the `match.route` RPC, updates the private
   object and completes the match for a second reward. The first-win item
   is backfilled once and stays unique across both wins.
5. The game stops. The installer selects the original version again and the drill revokes
   control access. The old binary refuses the version 18 database, then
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
