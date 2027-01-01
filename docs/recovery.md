# Move a game to a fresh self-hosted installation

The portable state is a PostgreSQL custom archive of the `keldryon` schema.
Keep the matching server version and your own database access. The destination
can serve players with the administrative API disabled. The Alpha supports
synthetic data on a trusted local machine.

## Rehearse the transfer

Run as a non-root user with Rust and the [PostgreSQL 16 tools](../CONTRIBUTING.md),
including `createdb`, `pg_dump` and `pg_restore` in the same directory as `initdb`.
Set `KELDRYON_PG_BIN` to that directory if `initdb` is outside your search path.

```sh
cargo build --locked
cargo xtask recovery
```

The [drill](../xtask/src/database/recovery.rs) takes no arguments. It starts two successive
PostgreSQL clusters with private Unix sockets and separate game processes on
loopback. It uses the compiled server, real HTTP calls and the same
[dump and restore functions](../xtask/src/database/mod.rs) as the Compose helper.
In this drill `pg_dump` opens the private output file directly so it can
update the catalog in place. Redirecting its output to a file opened in
append mode can leave a second catalog after the data. Compose streams the
archive over a pipe. The drill ignores inherited connection settings.
Docker, a hosted account and existing databases are unnecessary.

1. Two players register. One saves a profile and a private object. The pair
   finish one match and play the first move of another with a 300-second turn.
   The drill takes an owner-only snapshot while the game is idle between moves.
2. The drill finds the shortest prefix that `pg_restore --list` can read.
   It cuts one copy halfway through the remaining data and removes the last
   64 bytes from a second copy. Each catalog must open, each restore must fail
   and each new database must be left without the game schema. A separate
   connection checks the migration journal after any successful import command.
   The drill checks both original sessions, records, results and the reward
   before stopping the game and removing the cluster.
3. A new cluster imports the intact archive. The game starts without an
   administrator key. The old key receives `403 admin_disabled`, both old
   player tokens receive `401`, and both players sign in again with their
   existing secrets. The drill checks account IDs, visibility, exact versions,
   rejection of a stale write, the first reward and the pending turn.
4. The second player wins again. Retrying the final move fails with `409`.
   The ledger has exactly two rewards for two matches, totalling 20 coins
   and 2 points. The first entry is unchanged.

Expect both lines and a zero exit status.

```text
Damaged import rolled back, source verified and removed
Fresh cluster OK: new sessions, private records, resumed match, two rewards, admin disabled
```

Temporary clusters and archives are removed on exit, including handled
interruptions. A forced kill can leave local files or processes. The drill
tests application recovery on one machine. It does not measure a recovery
time guarantee or exercise a network transfer, Docker or a hosting provider.

## Cut over with local Compose

1. Keep the source project settings and matching version. Stop all game
   processes and other writers before the final [backup](operations.md#back-up-before-upgrades).
   Leave the source database available for the dump. Keep the source isolated
   from clients after the snapshot. Preserve its volume for rollback.
2. Protect the archive in transit and at rest. Verify its origin and integrity
   before restoring. Imported SQL runs with database privileges. Retain the
   archive outside the checkout with owner-only access. It includes account
   secret hashes and [persistent player data](../PRIVACY.md).
3. In a separate shell use the matching version and [first-start settings](operations.md#first-start)
   for a fresh project, volume and database password. Choose a different private
   directory and an unused loopback port. Leave `KELDRYON_ADMIN_TOKEN` unset.
   Start only the database with `docker compose up --wait db`. Set `archive`
   to the trusted dump path. Follow [restore into a new database](operations.md#restore-into-a-new-database)
   with an unused name. Check versions and counts before selecting the new
   `APP_DB` and starting the game.
4. Check readiness and sign in again. Discard cached record versions.
   Check a known profile, private object, wallet and match through the
   [player API](api.md). Reopen only one installation to clients.
   If verification fails, stop the destination and inspect it privately.
   Restore another fresh database on retry. To revert, stop destination writes
   before restarting the original version and database. Review old sessions
   on the original database. Writes to the two copies never merge.

## Recovery limits

The archive restores the snapshot. Later writes are lost on the destination.
Earlier credentials, access grants or deleted data can reappear. Review access
before reopening. Database roles, database passwords, administrator keys,
server settings, guest rooms and live connections require separate handling.

The incident history survives. Sessions, spectator invitations, [match leases](game.md), temporary party records, provider proofs and delegated staff credentials are excluded. A restored match starts
without an owner or prior epoch. A successful game action can acquire a fresh
lease. Epochs only coordinate servers sharing one database. They cannot
prevent concurrent writes to independent copies. Match deadlines continue
during downtime. A turn that expires before recovery cannot be resumed.

## Resume an interrupted counter game

When a game process stops, keep the same writable PostgreSQL database.
Reconnect to a healthy node, sign in if needed and read `match.get` with the
original match ID. Check the version and the remaining turn time before
retrying a move. Follow [match routing](failover.md) on `409 not_owner`.
A completed game already includes its reward. Retrying a committed move
cannot award it again.

Sparks revisions 1 and 2 and Stride revision 1 use snapshot format 1. Both
players accepting, every fourth move and the win each save a new snapshot.
It includes the last move number, seats, pinned rules, pile, last take,
deadline and winner. Up to three subsequent commands record their actor,
move number, take and database time. The move, checkpoint or command, lease
and any reward commit together. With the same intact database a process
crash loses zero acknowledged moves. The clock keeps running.

A read checks the stored SHA-256 checksums and replays the commands without
side effects. To advance the game, a node must first acquire the write
lease. It rebuilds the counter using the original times, compares it with
the current match row and checks the lease epoch again after the writes.
Missing commands, an unknown snapshot format or inconsistent state cause
`503 unavailable` for that game. Other games can continue. If the error
persists, preserve the database and verify a trusted backup before cutover.
Checksums detect accidental damage. A database writer could replace both
data and checksums.

Migration 19 takes each existing started counter as its initial snapshot
once. It cannot reconstruct the earlier commands. Keep a backup before
upgrading and [roll back](upgrade.md) with its matching server. A database
restore can lose every move since the archive. A lost Arena worker can
lose the entire in-memory race up to the last tick before the result was
committed. This procedure cannot restore that simulation.

After the build above, run the [counter drill](../xtask/src/database/match_recovery.rs)
with the same local PostgreSQL 16 tools.

```sh
cargo xtask match-recovery
```

Expect `Counter recovery OK`. The drill compares two isolated projects,
kills the writer after each acknowledged move, injects transaction failures
and checks damaged histories, legacy upgrade and a returning owner. It
advances lease expiry in the test database. The [failover drill](failover.md)
waits for real expiry. Both use disposable local data.

## Check a backup on a schedule

For dumps from Compose, set `KELDRYON_PG_BIN` to a PostgreSQL 16 tool directory with zlib support. A build without zlib can list a gzip archive and pass the rehearsal using its own uncompressed dump, then fail on the actual backup. Verify a dump from your source before scheduling the check.

After the build above, rehearse with synthetic data on a trusted Unix host.

```sh
cargo xtask verify-backup --test
```

Expect `Backup verification OK`. This runs two successful cycles, tries a truncated dump, incorrect profile and reward, and an older journal. It injects an interruption and an out-of-space error just before replacing the last good report. It checks the original sessions and retention on disk. No scheduler or service is installed.

For a recurring check, reserve one synthetic player with a saved profile and exactly one win worth 10 coins and 1 point. Keep this account unchanged. In a private file outside the checkout, store a JSON object with the player's `name`, `secret`, the full `profile.get` response under `profile` and the winning `match_id`. Use at most 64 KiB. Keep this file and the trusted [dump](operations.md#back-up-before-upgrades) private (0600). Verify the archive origin before import. A dump can execute SQL.

Set `archive` and `probe` to the input paths. Set `store` to a dedicated local directory outside the checkout and separate from both inputs. Create it once with `mkdir -m 700 "$store"`. After each completed dump, have your scheduler run this one-shot command from the matching checkout. Choose a positive retention period in days.

```sh
cargo xtask verify-backup "$archive" "$store" --keep-days 14 < "$probe"
```

The [verifier](../xtask/src/database/verify.rs) imports a private copy into a disposable PostgreSQL 16 cluster. It accepts no database address. It requires zero sessions, starts a matching loopback server and checks sign-in, profile version and contents, reward history and balance. Only then does it select `verified-<sha256>.dump` by atomically replacing `latest.json`. The printed report includes the digest, schema and Unix check time. `restore_ms` measures catalog check through committed import verification. `ledger_age_seconds` measures time since the newest reward across all players at check time. Quiet games can have old rewards even in a fresh dump. Other writes do not advance this clock.

Successful checks remove other managed dumps older than the chosen period by file modification time. Manage the original dumps and probe separately. On a nonzero exit inspect `latest.json` and verify the referenced digest before use. Free space or correct the inputs and retry. A forced kill can leave private scratch files. A failure after selection can leave cleanup incomplete. A journal with an earlier last reward cannot replace the selection.
