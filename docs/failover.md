# Match failover drill

Two local Keldryon processes share a fresh PostgreSQL 16 cluster. A synthetic
client uses [match.route](game.md#route-a-write) to select a writer. The
acceptance limits for **each** fault are a two-second lease, recovery within
five seconds and zero lost acknowledged moves.

## Run locally

Use a non-root account on Linux or macOS with Rust and the
[PostgreSQL tools](../CONTRIBUTING.md#disposable-postgresql-check), including
`createdb`. From the project root run

```sh
cargo build --locked
KELDRYON_PG_BIN="$(pg_config --bindir)" cargo xtask failover
```

The [drill](../xtask/src/database/failover.rs) accepts no connection arguments. It uses
loopback HTTP on temporary ports and private Unix sockets for PostgreSQL.
It sends fault signals only to game processes it starts. Success, assertion
failures, Ctrl+C and SIGTERM all trigger cleanup. Allow time for pending
operations and shutdown. Forcibly killing the test runner can leave children
or temporary files behind. Look for both PostgreSQL cuts and a final
`Failover OK` line.

## Pause during an update

Before the two between-request faults, the drill plays a separate match. A
temporary trigger sleeps for 800 ms after the second move updates a row.
The runner observes the PostgreSQL wait, pauses just the application process
and confirms the database session becomes idle in a transaction. PostgreSQL
must close that session within the three-second test window. A transaction-local
one-second idle limit releases the locks and rolls back the uncommitted turn.

The peer must read the first committed turn both during the pause and after
the lease expires. It retries the second move once at epoch 2 within five
seconds. On resume, the old request must return HTTP 503 and the old process
must read the same new version. The `In-flight pause` timer starts before
SIGSTOP and ends at the peer’s successful move. This case tests a pause before
commit. An HTTP response lost after commit still requires reconciliation.

## Between-request faults

1. The two participants submit ready checks through different processes
   from a shared start barrier. One check succeeds, the other returns
   HTTP 409 `not_owner`. Both routes agree on the owner and epoch 1.
2. After the first move, the runner pauses that owner with SIGSTOP and
   confirms the stop. The peer must refuse a valid move while the lease is
   live. It must also start a separate match for two other players and
   accept their first move without changing the first lease.
3. When the first lease expires, the peer must read the exact acknowledged
   snapshot and accept the second move at epoch 2. After SIGCONT, the
   original process must refuse a legal third move with `not_owner`.
   Its refusal must leave the snapshot and route unchanged.
4. The new owner accepts that same third move. The runner kills it with
   SIGKILL and verifies its exit. The surviving process must reject an
   early write, wait for expiry, recover the third move and accept the
   fourth at epoch 3.
5. The survivor finishes the game. Replaying the winning move must fail.
   The [wallet and ledger](economy.md) must show exactly one award of
   10 coins and one point for the winner.

## Disconnect one process from PostgreSQL

The [socket fixture](../xtask/src/database/pg_link.rs) forwards only the owner's database
traffic. In two fresh projects the second player takes the last spark at
version 5. The fixture closes all of that owner's database connections and
refuses new ones at a specific protocol message. Both calls return HTTP 503
`unavailable`. Read `match.get` on the peer before deciding whether to retry.

| Cut | Peer sees | Probe with the original version after lease expiry |
| --- | --- | --- |
| `before_update` drops the statement before PostgreSQL receives the move update | Version 5, one spark, no award | HTTP 200, version 6 and one award at epoch 2 |
| `after_commit` drops PostgreSQL's successful commit acknowledgement before the owner receives it | Version 6, winner and award already recorded | HTTP 409 `conflict`, no new lease or award |

During each cut `/readyz` changes from 200 to 503 on the isolated process.
The peer and a third process stay ready. The third process starts a match
and commits a move in a separate control database under a different role.

The peer also takes over a still-playable match from the isolated process
at epoch 2. After reconnection the old process is ready again but rejects
a legal move with `not_owner`. The peer accepts that exact move. Both clients
must agree on the saved turns and one win worth 10 coins, one point and
a single first-win item. A separate SQL connection checks the version and
ledger before and after retries.

## Reading the timings

The SIGSTOP and SIGKILL timers use the client's monotonic clock and start immediately before
the fault signal. `expiry` ends when the peer first reports an unowned
route. The client waits 25 ms between polls. The drill checks the lease
deadline against the database clock around the last write and never
updates deadlines directly. Some lease time elapses before the signal.

`recovery` ends at the first successful response to the next legal move.
It includes fault confirmation, polling, reading the saved snapshot and
committing the next move. `acknowledged_moves_lost=0` requires equality
with the last full HTTP 200 snapshot before takeover and a one-step version
increment on the next move.

For the two PostgreSQL cuts, `recovery` starts when the fixture severs the
link and ends at the peer's first successful move. This is the winning retry
for `before_update` and the next turn in the still-playable match for
`after_commit`. The finished game has no legal next move. The timer includes
the readiness checks and control write.

Each run gives one observation per fault on a single host with PostgreSQL
running throughout. The drill does not cover host failure, a database outage,
network partitions between machines or sustained load.

## Opt-in registry and client handoff

The drill above exercises the original unregistered workers. In a [registered project](cluster.md), route expiry reflects the worker heartbeat while the match is active. Stop accepting new matches with `admin.drain`. A clean stop releases ownership. A stopped or expired process can be replaced by an eligible worker in the same region.

The separate [TypeScript routing example](../sdk/routing.mjs) uses two live local processes and the caller's list of trusted loopback ports. It exercises lease transfer, an old writer and loss before and after a move. The harness injects loss in the client transport and a cycle with synthetic responses. A separate run replaces a registered worker while it still serves reads and routes the next write to its new generation. The actual writes and reward checks use PostgreSQL. Run `cargo xtask alpha sdk` after building. See [SDK recovery](sdk.md#routing-a-move) for the bounded retry policy.

## Test a second host

Use two authorized machines. The client host needs PostgreSQL 16 tools, OpenSSH with Unix socket forwarding, Rust and the local debug build. The worker host needs an unprivileged SSH account, a verified host key, GNU timeout and an executable private temporary directory under /tmp. Use a dedicated SSH alias without other forwards. The test does not change system services or expose a public listener.

Build the remote executable from the same checkout for the worker architecture. For an x86-64 Linux worker the following example uses the repository Dockerfile. Replace the alias with your test host.

```sh
cargo build --locked
docker buildx build --platform linux/amd64 --load -t local-keldryon-drill .
work=$(mktemp -d)
docker run --rm --platform linux/amd64 --network none \
  -v "$PWD/xtask/src/database/remote_worker.rs:/worker.rs:ro" \
  -v "$work:/out" rust:1.99-slim-bookworm \
  rustc --edition=2024 -O /worker.rs -o /out/controller
container=$(docker create local-keldryon-drill)
docker cp "$container:/usr/local/bin/keldryon" "$work/worker"
docker rm "$container"
cargo xtask two-hosts --host studio-test --binary "$work/worker" --arena
rm "$work/worker" "$work/controller"
rmdir "$work"
```

By default the test looks for `controller` beside `worker`. Use `--controller PATH` for a different location. The test uploads both executables into a private temporary directory, passes a disposable database login over stdin and forwards a private PostgreSQL socket. Only the test worker is paused. A second run interrupts the worker's database link before an update. Each trial requires zero lost confirmed commands, one writable owner, one result and one payout. Stop on any mismatch or a recovery pause of five seconds or more. The timer starts at the pause request or database cut and ends when the next move commits and the client receives the response. The optional Arena case includes both reconnects. Closing the controller stops the child. Normal cleanup removes both files, forwarding socket, remote directory and disposable database. If the SSH link fails, check that the fixture has timed out and remove only its own remaining test files.

Three consecutive runs on two machines on 2026-12-31 measured 1.227–1.339 s to resume play after a worker pause and 0.527–0.688 s after a database link cut. Turn-based Arena recovered in 1.790–2.049 s. Each of the nine matches retained every acknowledged command and issued one award. Connecting both Arena seats and confirming the first command before the pause took 5.327–6.153 s. This startup time is separate from the recovery measurement.

Earlier attempts on this link sometimes returned 503 during Arena admission. The server now reuses the verified session ID, uses typed queries and prepares six statements in one pipeline before taking the game lock. Session and ownership checks still run for each write. Admission deadlines are unchanged. Three successful runs do not establish reliability on a remote database. Keep normal workers near their database. If the probe exceeds the budget, stop new assignments, inspect the owner and saved version, and measure the database link before repeating the test. The drill does not simulate a full power failure or promote a database standby.
