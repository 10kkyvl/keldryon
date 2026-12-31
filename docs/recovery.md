# Move a game to a fresh self-hosted installation

The portable state is a PostgreSQL custom archive of the `keldryon` schema.
Keep the matching server version and your own database access. The destination
can serve players with the administrative API disabled. The Alpha supports
synthetic data on a trusted local machine.

## Rehearse the transfer

Run as a non-root user with Python 3.11+ and the [PostgreSQL 16 tools](../CONTRIBUTING.md),
including `createdb`, `pg_dump` and `pg_restore` in the same directory as `initdb`.
Set `KELDRYON_PG_BIN` to that directory if `initdb` is outside your search path.

```sh
cargo build --locked
python3 tools/recovery.py
```

The [drill](../tools/recovery.py) takes no arguments. It starts two successive
PostgreSQL clusters with private Unix sockets and separate game processes on
loopback. It uses the compiled server, real HTTP calls and the same
[dump and restore functions](../tools/backup.py) as the Compose helper.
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

Sessions, [match leases](game.md), temporary party records, provider proofs and delegated staff credentials are excluded. A restored match starts
without an owner or prior epoch. A successful game action can acquire a fresh
lease. Epochs only coordinate servers sharing one database. They cannot
prevent concurrent writes to independent copies. Match deadlines continue
during downtime. A turn that expires before recovery cannot be resumed.
