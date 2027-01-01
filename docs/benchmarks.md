# Local relay measurements

Run from the project root on Linux or macOS with Rust and Python 3.11+. After fetching the locked dependencies, use the same release profile for both tests.

```sh
cargo run --offline --locked --release --jobs 2 -- demo 30
python3 tools/load.py
cargo test --offline --locked --release --jobs 2 fanout_cost -- --ignored --nocapture
```

The demo builds the binary and checks a three-guest exchange. The [load test](../tools/load.py) starts a fresh release binary on an ephemeral loopback port. It passes only the loopback host and port settings to the child. It uses synthetic guests, no database, two-second socket timeouts and a 30-second run deadline. The first failed check stops the run with a nonzero exit, stage, completed sample count and one error. Discard partial results.

## What a sample measures

- **Loopback, microseconds.** Two full rooms, eight guests each. After 100 warmup rounds, measure 1,000 rounds. Each round sends a 128-byte sequence string from one rotating sender per room before reading any replies. Time runs from the first socket send through validation of all 16 events, including both senders' echoes, room codes, sender IDs and text. This includes Python reads and JSON decoding. Frame construction is outside each sample. `elapsed_ms` covers the measured loop including frame construction. `total_ms` also includes startup, setup, warmup, overload checks and shutdown.
- **Overload and recovery, untimed.** A ninth guest must get `room_full` and must be unable to publish. Both rooms must still deliver correctly. After one member leaves, the same rejected socket must join and broadcast successfully. The previous member and all current members must get the expected next reply on leaving. This checks [room admission](protocol.md). The separate Rust `rooms::tests::slow` test exercises eviction on queue overflow.
- **In-process, nanoseconds.** The manual [fanout_cost test](../src/rooms.rs) times one call to `Client::receive` for a 128-byte text field in one full room, including parsing, membership checks, serialization and eight enqueues. Each iteration drains and verifies all eight events outside the sample. `elapsed_ms` includes 1,000 warmups, 20,000 measured iterations and validation. A mismatch fails the test.

Both probes use nearest-rank percentiles. Each round waits for delivery before starting the next. Results cannot predict sustained throughput, concurrent user capacity, WAN latency or database performance.

## Serialization comparison

Local arm64 macOS run with Rust 1.99.1 and Python 3.14.7. Two clean copies used the same compiler, dependencies, workloads and process priority (`nice -n 10`). A built the message via `json!().to_string()`. B serialized a borrowed `Broadcast` directly with `serde_json::to_string`. Each ran the demo and a loopback warmup trial first. The fixed comparison comprised six pairs, alternating AB and BA. The decision rule required zero errors, a reduction of at least 10% in median in-process p50, and at most 5% growth in median loopback p95.

Each row lists one run in execution order. All 12 runs passed overload and recovery, with zero unexpected errors.

| Run | In-process p50 / p95 / p99 (ns) | Elapsed (ms) | Loopback p50 / p95 / p99 (µs) | Elapsed (ms) |
| --- | --- | ---: | --- | ---: |
| 1A | 833 / 1000 / 1125 | 73 | 115.96 / 163.04 / 202.12 | 139.31 |
| 1B | 583 / 708 / 792 | 67 | 118.71 / 168.29 / 213.04 | 142.93 |
| 2B | 542 / 708 / 792 | 66 | 117.12 / 162.83 / 199.17 | 140.20 |
| 2A | 833 / 1041 / 1125 | 73 | 117.62 / 172.33 / 226.25 | 141.28 |
| 3A | 875 / 1042 / 1125 | 73 | 122.38 / 173.25 / 211.42 | 147.65 |
| 3B | 542 / 708 / 792 | 65 | 114.92 / 157.83 / 209.29 | 138.04 |
| 4B | 542 / 708 / 791 | 65 | 113.42 / 172.54 / 203.42 | 138.82 |
| 4A | 834 / 1042 / 1125 | 73 | 121.42 / 171.42 / 208.71 | 146.14 |
| 5A | 833 / 1000 / 1084 | 72 | 114.79 / 152.08 / 200.83 | 136.77 |
| 5B | 542 / 708 / 791 | 66 | 109.67 / 150.33 / 205.75 | 132.29 |
| 6B | 542 / 708 / 792 | 66 | 117.25 / 159.04 / 212.25 | 140.36 |
| 6A | 834 / 1041 / 1125 | 73 | 118.54 / 158.67 / 209.88 | 140.65 |

Direct serialization reduced median in-process p50 from 833.5 ns (range 833–875) to 542 ns (542–583), about 35%. Median loopback p95 went from 167.23 µs (152.08–173.25) to 160.94 µs (150.33–172.54). These ranges overlap. The processing improvement met the rule, while the network results do not establish a user-visible speedup.

## One match and its delivery cost

Run `python3 -B tools/match_cost.py` after a debug build with the [local PostgreSQL tools](../CONTRIBUTING.md). The [trace](../tools/match_cost.py) contains two fixed synthetic inputs, start moving and stay idle. It sends the same JSON commands as relay text and as inputs to a trusted [arena](arena.md). It never archives packet contents.

The relay sample counts complete WebSocket frames from the sender to the relay and from the relay to **each** recipient, including the echo. For these short frames the independent calculation adds a two-byte frame header and four mask bytes on input, and a two-byte header per unmasked output. The harness compares that calculation to the actual transmitted buffer and bytes read by one and three clients. It excludes admission, room setup, control traffic, TCP and IP. On a fresh instance a local run produced 169 bytes in both cases, 193 bytes out for two deliveries and 579 bytes out for six. Sender ID width and envelope length can change these totals.

For each arena run the host measures elapsed time from connecting the clients to the terminal snapshot. The worker sums monotonic nanoseconds around synchronous rule steps only. The difference covers setup, waiting, scheduling and networking. A 350 ms input pause advances the fixed clock but its waiting time stays outside the measured handler. More idle steps can add actual work. The check reconciles the worker's time with exactly one stored result and ledger row by match ID, including a retry after the API restarts. Database work happens outside the timed interval. These local observations are neither CPU billing nor an estimate of production capacity.

## Size the outbound queue

Run `cargo test --locked rooms::limits`. Count serialized UTF-8 bytes for each recipient, including the sender. The fixture uses a 32-character room code and single-digit IDs. With single-digit sequence numbers the v2 envelope adds 19 bytes.

| Text | v1 bytes | v2 bytes | First limit with an unread v1 queue |
| --- | ---: | ---: | --- |
| 128 ASCII characters | 208 | 227 | Event 17, message count |
| 1,024 ASCII characters | 1,104 | 1,123 | Event 15, byte budget |
| 600 escaped control characters | 3,680 | 3,699 | Event 5, byte budget |

The 16 KiB per-reader budget still admits a maximum-length message. The 96 KiB room budget can hold ten 1,104-byte messages for each of eight participants. It stops a full room from tying up eight separate 16 KiB budgets. The 12 KiB replay buffer is separate. These are payload quotas. TCP overhead, task memory and allocator usage are additional.

## Ten minutes of mixed traffic

Run `cargo build --locked --release` and `python3 -B tools/soak.py` with PostgreSQL 16. The runner creates a disposable project and samples server RSS once a second using `ps`. Each second it starts two pairs of guests, exchanges messages, pairs two accounts and finishes two Sparks games. One player signs out and back in every ten seconds. Every minute it checks the RPC count, remaining connection tasks, rooms, tickets, queue bytes and live games. The last step reconciles the ledger and both balances.

The run stops at the first wrong result, more than one second of pacing lag, p99 over 100 ms, sampled server RSS above 128 MiB, growth above 32 MiB from the first minute peak or a failure to drain within three seconds. The latency series combines individual RPCs with completed echo-and-peer deliveries. It excludes setup, guest upgrades, shutdown and diagnostic reads.

On one local machine on 2026-12-31 UTC, ten 60-second windows completed 1,200 games, 2,400 guest connections and 12,122 RPCs before the two final balance reads. All ten windows drained with zero errors. The highest interval p99 was 13.724 ms. Peak sampled RSS was 7,440 KiB in the first minute, 7,472 KiB overall and 6,560 KiB in the last minute. This was a paced lifecycle test with two simultaneous guest sockets. It does not measure maximum concurrency, long-term memory stability or hosted Arena throughput.

The separate debug-build `python3 -B tools/metrics.py` drill recorded 28 numeric fields after 1,000 distinct room IDs. A controlled lock produced a 375 ms game wait and a 346 ms pool wait. In the clean copy, 900 measured `auth.me` calls per setting gave p50/p99 of 0.445/0.921 ms disabled and 0.455/0.884 ms enabled. The median difference was +2.25%. A separate local run gave −6.24%. The sign changed, so these trials cannot establish a stable overhead.
