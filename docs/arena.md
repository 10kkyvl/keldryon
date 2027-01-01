# A local two-player race

Build the same binary as the API. The standalone Unix example supplies synthetic seats, opens two loopback WebSockets and checks the race on both clients. It runs without PostgreSQL. See [dispatch](dispatch.md) for using a real match and recording a result.

```sh
cargo build --locked
cargo test --locked arena
python3 -B tools/arena.py
python3 -B tools/arena.py --isolation
```

## One process per race

A trusted dispatcher starts `keldryon arena` with an empty environment, private pipes and a deadline for startup. Send one UTF-8 JSON object on stdin with a trailing LF, at most 1,024 bytes including LF. The process waits for that line before starting its clock. Pass only these fields from the assignment, keeping the server credential with the dispatcher.

| Field | Meaning |
| --- | --- |
| `match_id`, `first_id`, `second_id` | Positive integer identifiers, two distinct players |
| `first_ticket`, `second_ticket` | Two independent random 16-byte values encoded as 32 lowercase hexadecimal characters each |

For standalone tests only, the dispatcher can supply `mode` (`fixed` by default, or `turn`), `wall_ms` (1–12,000, default 12,000) and `journal_bytes` (1–240, default 240). Unknown fields, equal tickets and invalid budgets fail before binding. The worker reads no database or operator configuration. Never send real tickets in URLs, arguments, logs or test reports.

Read one JSON object per line from stdout. The first event is `{"event":"ready","port":12345}` with the dynamically selected IPv4 loopback port. The process handles one match, emits one terminal receipt and exits. Stop and reap a child that misses the dispatcher's deadline. There is no automatic restart, reconnect or mid-game recovery.

## Players and rules

Use a WebSocket client with custom headers. Upgrade `GET /arena` on the announced port using HTTP/1.1, version 13 and one `Authorization: Bearer <ticket>` header. Both seats must connect within ten seconds of startup readiness. A successful upgrade consumes that seat. A missing, foreign or reused ticket during admission gets HTTP 401. The listener closes when both seats have joined. Connection order has no effect on the two lane indices.

Both clients receive the same initial text event and a new snapshot after each step.

```json
{"event":"state","match_id":7,"ticks":0,"positions":[0,0],"winner_id":null,"terminal":false}
```

- In `fixed` mode send `{"run":true}` to advance one unit per step. Send `{"run":false}` to stand still. The last setting accepted for each seat stays in effect. The clock starts with two idle players. It schedules one step every 50 ms even when both runners stand still. After a pause the scheduler executes at most four overdue steps, dropping excess debt and resuming one period later.
- In the standalone `turn` comparison each `true` command advances only its sender by one step. A `false` command and elapsed time each cause zero steps. This mode compares scheduling with the same race rules. It has no alternating-turn requirement.
- The first runner to reach ten wins. A simultaneous finish is a draw. The final snapshot sets `terminal` to true and carries `inputs`, the ordered list of applied masks. Add bit 0 to lane one and bit 1 to lane two on each step. For example, ten masks of 2 end at `[0,10]` with the second player's ID as `winner_id`. A draw leaves `winner_id` null. The journal is local to this process and visible to the two players on completion. Clients may retain their copies.

The worker sends the dispatcher a receipt such as `{"event":"result","match_id":7,"winner_id":9,"ticks":10,"simulation_ns":1250}`. Only a decided win produces a result. A failed final notification cannot undo it. A stop replaces `winner_id` with `reason` and changes `event` to `stopped`. Discard stopped receipts for award purposes.

| Reason | Condition |
| --- | --- |
| `join_timeout` | Both seats did not join before the shared deadline |
| `time_limit` | Match wall time elapsed after both joined |
| `memory_limit` | The next one-byte input mask would exceed the preallocated journal |
| `input_limit` | A frame or assembled message exceeded 128 bytes, or a seat exceeded 512 incoming messages including controls |
| `protocol` | Invalid command, unsupported message or framing failure |
| `disconnected`, `io` | Peer closed or delivery or listener failed |
| `draw` | Simultaneous finish |

One handshake at a time and each snapshot delivery have a 500 ms budget. No unbounded outbound queue is used. Each socket has a 4 KiB write buffer limit. Separate runtime, socket and operating system memory costs remain. The journal bound applies to applied inputs only.

`simulation_ns` sums monotonic elapsed nanoseconds inside the synchronous rule step including journal insertion. Waiting to join, waiting between steps, input decoding, network writes and snapshot serialization are excluded. A scheduling interruption inside that short measurement can still affect it. This is an elapsed-time sample, unsuitable as a CPU quota or billing guarantee. Controlled-clock tests compare single-step delivery with batched polling and repeat the same inputs. Real network arrival timing can change the applied masks.

The standalone check also suspends its own idle fixed-step child with `SIGSTOP`. It measures a second race from process launch through the final state on both sockets, then resumes the original worker with `SIGCONT`. Its four-byte journal permits four idle steps before a controlled memory stop. The exact catch-up limit is tested separately by polling the scheduler twice at the end of a one-hour virtual pause.

## Rejoin a match on the API process

For a recoverable race, run the API with PostgreSQL 16 with migrations through 0025. Migration 0022 introduced race snapshots. Set `KELDRYON_ARENA_RESUME=1` for a command-driven race or `KELDRYON_ARENA_RESUME=fixed` for 50 ms steps. The default `0` disables this endpoint on the API. The standalone worker above keeps its one-use tickets. The first successful admission pins the clock for this race, even if another process takes over.

1. Have both accounts call `queue.join` with `{"region":"test","turn_seconds":60,"ruleset":"arena"}`. Find the match through `match.current` and use [match routing](failover.md) to send both `match.ready` confirmations to the owner.
2. Once the match is `playing`, open `GET /arena` on the trusted API port, with one `Authorization: Bearer <player session token>` and one `X-Keldryon-Match: <match_id>` header. Only Arena revision 1 supports this path. The first admission and [standalone allocation](dispatch.md) exclude each other. Skip `admin.allocate`, `arena.ticket` and the worker when using the API path.
3. Read the first full snapshot. Wait for `ready: true` before sending a command. The following example is for the first player waiting for the second.

```json
{"event":"state","match_id":7,"seat":0,"epoch":1,"mode":"turn","ready":false,"accepted":[0,0],"held":[false,false],"ticks":0,"positions":[0,0],"inputs":[],"winner_id":null,"terminal":false}
```

Send `{"seq":1,"run":true}`. Keep one command outstanding per player. Increase `seq` by one after `accepted[seat]` confirms it. A repeated number, a gap or a command while waiting returns the current snapshot without accepting the command. In `turn`, `false` consumes the next number without a step. In `fixed`, `held` records both current settings. Every snapshot includes all masks from the start. Replace local state with it, even when intermediate steps were skipped during delivery. The limits are 128 bytes per command, 512 incoming messages per connection and 512 accepted commands per seat.

On disconnect, repeat the upgrade with a valid session for the same account. A successful replacement fences the old socket. Once a newer session has taken the seat, an earlier session cannot control it. After a process change, consult `match.route`, reconnect both players and use the new `epoch`. Resume only unconfirmed commands. The timer pauses while a seat is known to be absent. A handler that stops refreshing presence loses it after 1.5 seconds. A silent network failure may take longer to detect. Both players have ten seconds from the second ready confirmation to join. Once both join, the absolute deadline is 25 seconds later. Rejoining never extends it.

A win commits the result, ten coins, one point and any first-win grant together. Rejoining a completed race returns its terminal snapshot without another award. A simultaneous finish or reaching 240 ticks without a winner closes with `terminal: true`, `winner_id: null` and no award. In that case `match.get` reports `expired`. A deadline without a finish releases both seats and returns HTTP 410 on rejoin. Start another match. HTTP 401 requires a valid current session. For 409 check routing and the pinned rules or standalone assignment. A damaged snapshot fails closed with 503. Keep the match and database intact for diagnosis.

This local example polls PostgreSQL and saves a bounded snapshot under the shared game lock. It retains the journal, two numerical session IDs and seat generations with the match, without bearer tokens. To test two real processes, including a suspended owner, run from the repository root after building with [local PostgreSQL tools](../CONTRIBUTING.md). The test removes its temporary cluster and prints `Arena rejoin OK, both clocks, fenced takeover and one award`.

```sh
python3 -B tools/arena_rejoin.py
```

## Resource isolation experiment

`--isolation` runs the trusted race alongside a fixed Python pressure fixture. The supervisor requires Linux or macOS with Unix process limits and an accessible `/bin/ps` RSS reading. It fails closed when those checks or worker setup fail. Both children start with empty environments and private pipes. Python runs with `-I -S`. No supplied program, plugin, path or source is accepted by the handlers.

The fixture installs a one-second kernel CPU limit and disables core files. Four cases exercise a 250 ms wall-time budget, a 48 MiB sampled resident-memory threshold, 64 input bytes and 64 output bytes including control markers. A single controlled 64 MiB allocation deliberately crosses the RSS threshold. Sampling can detect an excess only after allocation. This experiment assumes trusted handlers with bounded allocations. It offers no hard resident-memory ceiling, filesystem confinement or protection from arbitrary code.

The supervisor expects `time_limit`, `memory_limit`, `input_limit` and `output_limit` twice each, reaps each fixture and never retries a failure automatically. The race must finish with ten steps in lane one, the exact ten-mask journal, identical snapshots on both sockets and the matching result. The reported maximum covers the ten loopback intervals from sending a command to reading both snapshots. It includes Python and local scheduling costs. It is a diagnostic sample under injected load.

## Run two different SDKs

Build with `cargo build --locked`. With the [client toolchains and PostgreSQL 16](../CONTRIBUTING.md), run `python3 -B tools/arena_clients.py --engine godot`. To select a specific client, try `python3 -B tools/arena_clients.py go`. Resolve the logical server from the trusted local map. Keep both players' credentials separate. After a terminal state, close the socket promptly. The server gives clients up to 500 ms to close so native clients can consume that final event. If delivery fails, check `match.get` after settlement.
