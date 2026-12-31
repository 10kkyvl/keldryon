# ADR 001 · One owner for local relay

Accepted for the prototype. A single current-thread Tokio runtime owns one binary. Hyper handles one bounded HTTP/1 exchange per socket. Tungstenite handles the upgrade, masking, control frames and frame limits. Direct HTTP service lets the same tracked task own the socket across upgrade and preserve read-ahead. A router plus separately spawned upgrades adds lifecycle accounting for two routes. A separate gateway, broker, database or per-room runtime would add coordination before any need for cross-process work.

## State and delivery

The listener owns a JoinSet. Each connection owns a cancellation receiver and, after admission, one client guard. A shared mutex serializes membership checks and mutations for all rooms. No lock spans network I/O or an await. Serialization and at most eight nonblocking enqueue operations run under the lock. This trades parallelism for an unambiguous ordering point. A room stores member IDs, each peer stores at most one code. Leave, guard drop and overflow share idempotent cleanup. Dropping an evicted guard later cannot remove a new peer because IDs increase within a process.

A server-derived ID is the only sender. Rooms are bearer capabilities within one local game. There are no separate projects or tenants. Future tenancy requires an authenticated project namespace in lookup, access control and quotas before sharing processes. Event order is the lock order, per-recipient FIFO, with no durable retry. Already queued events can precede the leave response. Fan-out encodes once and clones shared text. Profile before batching or changing allocators.

Each admitted guest has one immutable monotonic deadline. A socket timer handles expiry even without traffic. A command can run before a due timer gets scheduled, so the state owner checks the ordered set of deadlines under the same lock before applying each command. This prevents a stale sender, recipient or room code from participating in that command. Removing a peer also removes its timer entry.

The remaining session time caps each outbound write. An interrupted write ends the transport to avoid flushing buffered events after expiry. Otherwise the socket task releases membership before spending up to two seconds on the optional expiry close frame.

| Bound | Behavior |
| --- | --- |
| 128 TCP tasks including handshakes | Close excess sockets immediately |
| 5 s HTTP exchange, 16 KiB HTTP buffer | Drop stalled connections, reject oversized headers |
| 128 tickets, 30 s validity | Check on redemption, prune on issuance and every second |
| 15 min from successful ticket redemption | Expire membership even while messages are flowing. A new session requires a new ticket |
| 32 rooms, 8 participants each | Reject excess, delete empty rooms immediately |
| 4096 bytes inbound, text field 1024 bytes | See [protocol](protocol.md) |
| 16 queued events per client | Full or closed queue removes the client immediately and cancels its reader. An in-flight write can finish within its deadline |
| 8 KiB initial read buffer, 16 KiB maximum write buffer | Each write or control flush has a 2 s deadline |
| 60 s without inbound frames completing a message or control | Drop socket. Outbound traffic alone does not keep a guest alive |
| 3 s shutdown budget | Stop accepting, cancel handlers, join tasks, abort remaining tasks on deadline and report failure |

Queue capacity bounds event count. Outbound JSON can expand escaped text up to six bytes per input byte plus envelope. Budget for socket buffers, tasks and allocator overhead separately. The cancellation deadline relies on cooperative tasks. There is no delivery drain guarantee on shutdown.

## ADR 002 · Persistent services in a separate API

The same listener can serve a local account API. Guest delivery and guest identities remain in memory. PostgreSQL provides durable accounts, version checks, match transitions and rewards. The binary embeds the SQL, console and route table. A new build picks up changes to these files. Startup without a database leaves the relay and static assets available. The readiness probe performs a bounded database query only when configured.

Run the migration subcommand explicitly. It takes a transaction-scoped advisory lock and reapplies eighteen replayable migrations in one transaction. It rejects missing or unknown versions before commit. Normal startup checks the exact ordered set of version numbers without writing. This check does not detect arbitrary changes to a table definition. Keep the matching binary and a pre-upgrade backup.

Each RPC uses one transaction from a pool of eight connections. The server limits bodies to 16 KiB, database statements to 2.5 seconds, lock waits to 1.5 seconds, idle time between SQL commands in a transaction to one second and a complete RPC to four seconds within the five-second HTTP budget. An interrupted client may miss a committed response. Per-process login and registration limits share one 60-second window.

Account row locks order session issuance, rotation and operator changes against authenticated actions. Object writes use a new sequence value at every version to prevent stale writes after deletion. Lobby, matchmaking and social mutations use separate transaction locks. A lobby challenge acquires the lobby lock before the game lock. A winning move and one ledger entry keyed by match ID commit together. This design bounds concurrency and simplifies ordering at the cost of write throughput. Rankings are computed from the ledger. No cache or background worker holds the authoritative PostgreSQL game state.

Account presence comes from explicit lobby heartbeats. After acquiring the account and service locks, the match insertion checks both heartbeats or the selected queue ticket, the current budget period and occupied slots against one PostgreSQL statement timestamp. This prevents combining eligibility from before a wait with a slot that opened during the wait. An expired ticket is discarded and selection resumes in queue order.

The guest WebSocket protocol has its own identities and time limits. Clients can wait for inbox events and poll for lobby and match state. The counter sample uses discrete turns and database deadlines. The race uses an independent clock. See [the API guide](api.md) and [integration checks](../CONTRIBUTING.md).

## ADR 003 · A single database orders match ownership and capacity

Several game processes can serve one game against one writable PostgreSQL database. Each process generates a fresh random routing ID at startup. A committed ready response or move establishes or refreshes a two-second lease for that match. A takeover after expiry or release increments an epoch. The transaction checks the owner, epoch and database clock again before committing. The lease row stays locked until transaction completion. An expired timestamp alone cannot preempt a database transaction already holding a lock. PostgreSQL closes the connection and rolls back an idle RPC or release transaction after one second. This frees locks even if the application process is suspended. Active SQL has a separate statement deadline. Clean shutdown attempts to release leases within the existing shutdown deadline. A failed release falls back to expiry.

A participant can inspect `match.route` on each known local process. The response contains identifiers only. The server never proxies a request. The optional [SDK helper](sdk.md#routing-a-move) can resolve a process ID within a trusted map. After a timeout read `match.get` and the committed version before attempting another write. A paused or killed worker has no private simulation state to transfer. The [fault drill](failover.md) recovers the exact committed turn and checks that a stale writer cannot issue an extra reward. Database availability, network partitions and split-brain PostgreSQL primaries are outside this result. Guest rooms remain process-local.

One database holds one project's [capacity policy](budget.md). Policy changes and reservations use the same transaction lock as both ways to create a match. An event records the policy and cumulative reservation snapshot for the UTC month. Booking and admission are separate operations. A full project can finish existing games. There is no implicit purchase. The [project drill](projects.md) separates database roles and operator credentials. Separate databases on one machine do not partition CPU, memory or disk I/O.

## ADR 004 · Offline operation and exit

The [local controller](byos.md) can only select signed, staged binaries or report their status. The operator pins the signing key, manages the database and starts the game. No updater is in the request path. Separate [recovery](recovery.md) checks restore into a fresh cluster. A backup excludes sessions and claims on the source cluster. Each restored database has its own epoch history. Stop source writes before cutover. Live migration between databases remains outside this release.

## ADR 005 · Extending the local API

The server keeps the existing guest wire protocol and v1 RPC responses. Compiled [rule handlers](../src/api/rules.rs) receive the authenticated turn and server time. A selection joins only a matching queue and stays with its match. The host holds the game lock, owns leases, rejects stale commands, rechecks the deadline on write and commits any rewards. These examples fit a two-seat counter game. There is no dynamic module loader.

An [atomic save](data.md) serializes requests for the same owner and records a receipt in the same transaction. The client can edit its own objects. Server-issued items instead derive from a separate [grant ledger](economy.md). Roles for managing the installation are independent of player sessions. Disable operations release temporary party seats. Blocking orders lobby, social and party mutations in that order.

[Inbox delivery](notifications.md) uses a coalesced process-local wake-up. The event data stays in PostgreSQL. A final authenticated read handles changes made on a different process. A wait holds one of 32 permits and no idle transaction. This works with the bounded HTTP exchange and avoids a second socket protocol.

## ADR 006 · Placement and dedicated matches

Each project can enable a [process registry](cluster.md). A named process registers after binding its listener and refreshes its registration on the existing Tokio runtime. The database orders pairing, drain, per-node capacity and the project budget under the game transaction lock. A live assignment reserves a slot until the match deadline or completion. The registry keeps ownership visible across pauses between turns. Each individual write still takes a short fenced lease. Backups omit claims, process registrations and pending handoffs.

The [arena example](arena.md) runs in its own process. In command mode each accepted input triggers a step. In fixed mode the clock drives 20 steps per second including idle periods. The worker bounds catch-up to four steps and retains at most 240 step inputs. [Timing](benchmarks.md#one-match-and-its-delivery-cost) excludes network waits. A trusted dispatcher supplies the pair and submits the single result to the current owner. PostgreSQL owns the settlement. The worker owns its transient simulation and cannot resume a dropped connection. [Dispatch](dispatch.md) describes the three deadlines and retry boundaries.
