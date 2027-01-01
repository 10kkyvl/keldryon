# Operating two isolated games

A project consists of one PostgreSQL database, a dedicated database login,
one owner credential, optional delegated staff tokens and the processes configured for that game.
Processes in the same project share accounts, match capacity, request IDs and
the [monthly budget](budget.md). Guest rooms remain local to each process.
Use a separate endpoint per game. There is no project selector in a player
request.

## Rehearse isolation and recovery

Use a non-root account, Rust and [PostgreSQL 16](../CONTRIBUTING.md)
with `createdb`, `pg_dump` and `pg_restore` next to `initdb`. Set
`KELDRYON_PG_BIN` to that directory if needed. From the project root run

```sh
cargo build --locked
cargo xtask projects
```

The [drill](../xtask/src/database/projects.rs) accepts no connection settings or target
database arguments. It creates a temporary cluster with PostgreSQL TCP
disabled, a private Unix socket and synthetic credentials. The compiled
servers receive real HTTP requests on loopback. The test runs both workloads
concurrently and expects these totals.

| Game | Processes | Blocks | Model cents per block | Monthly cap and reserved cents | Playing matches | Statement events |
| --- | ---: | --- | ---: | ---: | ---: | ---: |
| A | 2 | 50 shared | 550 | 27,500 | 50 | 51 |
| B | 1 | 52 shared with HA and 1 GiB storage each | 1,108 | 57,616 | 52 | 53 |

1. The cluster switches from private bootstrap access to SCRAM password
   authentication before starting the games. Each owner connects to its own
   database. A wrong password fails authentication. The other game's valid
   login fails the database permission check. Players with the same name
   can sign in only with their own game secret. Foreign sessions and operator
   keys receive HTTP 401 on the other game.
2. Each game reserves all but one block. Four different orders race for the
   last block with two copies of each order. One pair returns the same receipt
   twice, the other six requests return `409 budget_exceeded`. The test
   reconciles each receipt, running total, quote and slot count against the
   statement. Both projects can reuse the same request IDs independently.
3. Four independent pairs race for the last match slot in each game.
   One reaches the ready check and three receive `429 capacity_full`.
   The winning pair accepts and plays a move. Both projects reach their
   exact caps. New pairings still fail while all slots are in use.
4. With writes paused, the drill exports all of A's events to private JSON
   using `admin.statement`, passing each `next` value as `after` until null.
   It stops the servers, [backs up](../xtask/src/database/mod.rs) A, creates a fresh
   database, reapplies its access rules and imports the archive. The new
   process uses a fresh operator key. Session rows are absent and old keys
   and player tokens fail.
5. Replaying the winning order returns the original receipt. A fresh order
   exceeds the limit. The drill compares the complete statement and budget
   including occupied slots. After signing in again, players finish a saved
   match. One waiting pair can then use the released slot.

A successful run exits with status zero after cleanup. The archive, statement,
password file and databases stay in the temporary directory and are removed
on normal exit or a handled interruption. A forced kill can leave files and
processes. Verify their origin before cleanup. The test expects one UTC month
and live 300-second turn and queue deadlines throughout the run.

## Operator checklist

- Allocate a separate database and role per game. Keep cluster administration
  separate. Deny access from other clients during setup. Revoke the default
  grant with `REVOKE CONNECT ON DATABASE game_a FROM PUBLIC` for each database
  before admitting clients, including on restore. The owner retains access.
  Check inherited roles, existing connections and direct grants as well.
  Test a successful connection as the intended login and a denied connection
  as another game's login.
- Configure each process with its own game's `KELDRYON_DATABASE_URL` and
  `KELDRYON_ADMIN_TOKEN`. Keep operator keys out of player clients. Rotate
  them on every process for that project together. Configure the budget and
  reserve capacity before opening admission. Check again after UTC rollover.
- Keep [backups and exports](../PRIVACY.md) private and separate by project.
  Use opaque request IDs. Stop writers before the final export and dump.
  Use the [recovery procedure](recovery.md) to verify a fresh destination.
  Compare the statement, policy, period and active games before reopening.
  Account for elapsed deadlines and a possible month change. On mismatch,
  keep the destination closed. Roll back to the preserved source only after
  stopping all destination writers. Independent databases cannot merge writes.

This drill uses one trusted OS account and one host. The database owners
can change their own schemas. Host administrators and the PostgreSQL
superuser can access every project. Shared CPU, memory, storage and cluster
failures can affect both games. Separate credentials do not isolate hostile
processes running under the same OS identity. The check exercises admission
and accounting only. It provisions no machines or standby, makes no payments
and establishes no hosting capacity, availability or recovery-time guarantee.
