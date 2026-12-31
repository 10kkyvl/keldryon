# Match failover drill

Two local Keldryon processes share a fresh PostgreSQL 16 cluster. A synthetic
client uses [match.route](game.md#route-a-write) to select a writer. The
acceptance limits for **each** fault are a two-second lease, recovery within
five seconds and zero lost acknowledged moves.

## Run locally

Use a non-root account on Linux or macOS with Python 3.11+ and the
[PostgreSQL tools](../CONTRIBUTING.md#disposable-postgresql-check), including
`createdb`. From the project root run

```sh
cargo build --locked
KELDRYON_PG_BIN="$(pg_config --bindir)" python3 tools/failover.py
```

The [drill](../tools/failover.py) accepts no connection arguments. It uses
loopback HTTP on two temporary ports and a private Unix socket for PostgreSQL.
It sends fault signals only to game processes it starts. Success, assertion
failures, Ctrl+C and SIGTERM all trigger cleanup. Allow time for pending
operations and shutdown. Forcibly killing the test runner can leave children
or temporary files behind.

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

## Reading the timings

Both timers use the client's monotonic clock and start immediately before
the fault signal. `expiry` ends when the peer first reports an unowned
route. The client waits 25 ms between polls. The drill checks the lease
deadline against the database clock around the last write and never
updates deadlines directly. Some lease time elapses before the signal.

`recovery` ends at the first successful response to the next legal move.
It includes fault confirmation, polling, reading the saved snapshot and
committing the next move. `acknowledged_moves_lost=0` requires equality
with the last full HTTP 200 snapshot before takeover and a one-step version
increment on the next move.

Each run produces one observation per fault on a single host with a healthy
shared database. Database failure, network partitions and recovery under sustained load remain untested.

## Opt-in registry and client handoff

The drill above exercises the original unregistered workers. In a [registered project](cluster.md), route expiry reflects the worker heartbeat while the match is active. Stop accepting new matches with `admin.drain`. A clean stop releases ownership. A stopped or expired process can be replaced by an eligible worker in the same region.

The separate [TypeScript routing example](../sdk/routing.mjs) uses two live local processes and the caller's list of trusted loopback ports. It exercises lease transfer, an old writer and loss before and after a move. The harness injects loss in the client transport and a cycle with synthetic responses. A separate run replaces a registered worker while it still serves reads and routes the next write to its new generation. The actual writes and reward checks use PostgreSQL. Run `python3 -B tools/alpha.py sdk` after building. See [SDK recovery](sdk.md#routing-a-move) for the bounded retry policy.
