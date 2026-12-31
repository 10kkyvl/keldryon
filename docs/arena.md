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

## Resource isolation experiment

`--isolation` runs the trusted race alongside a fixed Python pressure fixture. The supervisor requires Linux or macOS with Unix process limits and an accessible `/bin/ps` RSS reading. It fails closed when those checks or worker setup fail. Both children start with empty environments and private pipes. Python runs with `-I -S`. No supplied program, plugin, path or source is accepted by the handlers.

The fixture installs a one-second kernel CPU limit and disables core files. Four cases exercise a 250 ms wall-time budget, a 48 MiB sampled resident-memory threshold, 64 input bytes and 64 output bytes including control markers. A single controlled 64 MiB allocation deliberately crosses the RSS threshold. Sampling can detect an excess only after allocation. This experiment assumes trusted handlers with bounded allocations. It offers no hard resident-memory ceiling, filesystem confinement or protection from arbitrary code.

The supervisor expects `time_limit`, `memory_limit`, `input_limit` and `output_limit` twice each, reaps each fixture and never retries a failure automatically. The race must finish with ten steps in lane one, the exact ten-mask journal, identical snapshots on both sockets and the matching result. The reported maximum covers the ten loopback intervals from sending a command to reading both snapshots. It includes Python and local scheduling costs. It is a diagnostic sample under injected load.
