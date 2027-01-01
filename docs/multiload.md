# Match latency across two local servers

[Run the benchmark](../tools/multiload.py) from the project root with the
[PostgreSQL 16 tools](../CONTRIBUTING.md#disposable-postgresql-check), including
`createdb`, and the locked Cargo dependencies available locally. For a specific
installation, set `KELDRYON_PG_BIN` to its binary directory. Rebuild after
changing the server or migrations.

```sh
cargo build --offline --locked --release --jobs 2
python3 -B tools/multiload.py
```

Each of three trials starts a fresh disposable PostgreSQL cluster on a private
Unix socket and two release processes on separate loopback ports. Each trial
uses the default disabled match budget and 16 synthetic accounts. The script
accepts no endpoints or credentials. It removes the cluster after the trial.

## Workload and acceptance

A client thread drives both sides of one [match](game.md) in its own queue
region. Each batch divides matches equally between the two owners. Both
endpoints must agree on each lease before a barrier releases all clients.
Each client plays `3, 2, 3, 2, 1, 1` through the owner. After each
`match.move`, the other player calls `match.get` on the second server before
the next turn. The client checks the move version, players, next turn,
remaining pile, deadline progression and winner, then requires an identical
snapshot from the other process.

| Phase | Concurrent matches | Batches | Moves | Reads |
| --- | ---: | ---: | ---: | ---: |
| Warmup | 8 | 2 | 96 | 96 |
| Steady | 2 | 48 | 576 | 576 |
| Peak | 8 | 12 | 576 | 576 |
| Recovery | 2 | 48 | 576 | 576 |

A sample starts immediately before a single HTTP call and ends after response
validation. It includes Python JSON encoding, a fresh TCP connection, database
work, JSON decoding, schema checks and game assertions. Phase elapsed time
also includes thread setup, matchmaking, ready checks, route checks and
synchronization. Cluster startup and registration precede the phases.

The preselected limit is **p99 at most 50 ms** for each operation in each
measured phase of each trial, with **zero errors** throughout. Percentiles
use nearest rank on unrounded nanoseconds. Warmup results print separately
and do not count toward the latency limit. The script exits unsuccessfully on
a missed limit. A failed request or assertion stops the run at the first
observed failure. Discard partial results.

## Local results

Keldryon 0.2.0, migrations 0001–0010, arm64 macOS, 12 logical CPUs, Rust 1.99.1,
Python 3.14.7 and PostgreSQL 16.16. All 10,368 measured requests passed across
the three trials, with zero errors. Each row covers 576 writes and 576 reads.
All times are milliseconds.

| Trial | Phase | Move p50 / p95 / p99 | Read p50 / p95 / p99 | Elapsed |
| ---: | --- | ---: | ---: | ---: |
| 1 | steady | 0.887 / 1.387 / 1.703 | 0.514 / 0.678 / 0.779 | 742.6 |
| 1 | peak | 3.592 / 4.569 / 4.997 | 0.581 / 0.757 / 0.940 | 604.4 |
| 1 | recovery | 0.887 / 1.321 / 1.627 | 0.527 / 0.679 / 0.756 | 769.2 |
| 2 | steady | 0.949 / 1.503 / 2.247 | 0.561 / 0.754 / 1.520 | 816.4 |
| 2 | peak | 3.552 / 4.445 / 17.269 | 0.574 / 0.743 / 1.466 | 594.6 |
| 2 | recovery | 0.881 / 1.293 / 1.485 | 0.520 / 0.669 / 0.739 | 753.3 |
| 3 | steady | 0.907 / 1.393 / 1.738 | 0.535 / 0.708 / 0.806 | 769.1 |
| 3 | peak | 3.536 / 4.324 / 8.952 | 0.592 / 0.748 / 1.139 | 586.2 |
| 3 | recovery | 0.865 / 1.263 / 1.528 | 0.513 / 0.665 / 0.735 | 738.6 |

Peak write p99 varied from 4.997 to 17.269 ms. After returning to two clients
it ranged from 1.485 to 1.627 ms. Clients wait for each reply, so demand
slows when responses slow down. The results describe this short loopback
workload only. They do not establish production capacity, sustained throughput,
wide-area latency or recovery time after a server failure.

A repeat after adding the idle transaction timeout used the same phases and
sample counts with the [portable release build](../tools/portable.py).
All 10,368 measured requests passed again. Maximum p99 across the nine
measured phases was 9.162 ms for moves and 1.975 ms for reads. Treat the two
runs as separate observations. They do not isolate the cost of the timeout.
The [failure drill](failover.md) measures time to recover separately.

## Run 32 API-hosted Arena matches together

Use the same prerequisites as above, plus Python 3.11+ and `ps` on macOS or Linux.
Run [the Arena check](../tools/arena_load.py) from the repository root.

```sh
cargo build --offline --locked --release --jobs 2
python3 -B tools/arena_load.py
```

For a quick functional check with four matches and no warmup, use the debug build.

```sh
cargo build --locked
python3 -B tools/arena_load.py --smoke
```

Expect `Arena load OK, both seats and all awards verified`. Each invocation removes
its own temporary PostgreSQL cluster. Discard incomplete runs. If the latency
limit fails, compare the reported game lock waits and check for other work on
the host before investigating individual SQL statements.

One process runs [Arena](arena.md) in `turn` mode. After eight warmup matches,
the check registers fresh accounts, pairs them and opens 64 loopback WebSockets.
It verifies 32 playing matches and 64 live connections before releasing all
players together. Both seats send nine `run=true` commands each, waiting for
their own acknowledgement after every command. Once both reach nine, one
sends the winning command. The winning lane alternates between matches.

Each of 608 samples starts just before the send and ends after validating the
sender's acknowledgement, including any intervening peer updates. The test
checks both terminal journals, the match, both balances and the database
records for every pair. Each winner must receive exactly ten coins, one point
and one first-win pin. The other player earns nothing. Play time includes
both terminal deliveries. Setup, cleanup and reconciliation are separate.

### Compare database waits

One diagnostic build per variant also timed Arena pool checkout. To reproduce,
in a separate copy start `let wait = crate::metrics::POOL.start();` immediately
before checkout in `Seat::update` in [arena_resume.rs](../src/api/arena_resume.rs)
and call `drop(wait);` immediately after it. Rebuild and run the full check.
The regular pool timer covers ordinary RPCs only. Both wait means use counter
differences from the pre-launch snapshot to cleanup, including periodic polls.
An operation can straddle a sampling boundary.

Waiting for a pool connection was the longer measured wait. With the original
queries it averaged 46.957 ms (857 samples), compared with 6.217 ms for the
game lock (858). Each waiter on that lock already occupies a connection.
Reusing five fixed prepared statements per connection inside the lock lowered
the observed means to 29.134 and 3.900 ms (755 samples each). No player state
is cached. The transaction, authorization and lease checks stay in place.

### Local comparison

The preselected limits were zero errors, acknowledgement p99 at most 400 ms,
sampled server RSS at most 128 MiB and cleanup within three seconds. Cleanup
checks connections, relay state, active and waiting pool users, queued players
and playing matches. The adoption rule required at least a 15% reduction in
median trial p99, no increase in median p50 and at most 8 MiB extra peak RSS.

Two separate release builds used the same 0.4.0 sources through migration
0022, Rust 1.99.1, Python 3.14.7, PostgreSQL 16.16, arm64 macOS, 12 logical
CPUs, one single-thread Tokio runtime and eight pool connections. A used the
original queries. B used `prepare_cached` for snapshot reads and writes, peer
presence, session validity and the deadline. Neither build had the extra
pool timer. Run order and nearest-rank times in milliseconds follow. RSS is
sampled before play, roughly every 50 ms during play and after cleanup,
excluding clients and PostgreSQL.

| Run | p50 / p95 / p99 | Setup | Play | Cleanup | Peak RSS (KiB) | Errors |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 A | 55.635 / 122.199 / 132.393 | 523.7 | 868.6 | 4.8 | 9920 | 0 |
| 2 B | 36.967 / 74.048 / 74.433 | 488.9 | 564.7 | 3.7 | 9616 | 0 |
| 3 B | 36.799 / 73.149 / 73.925 | 530.2 | 565.9 | 4.0 | 9872 | 0 |
| 4 A | 52.735 / 106.638 / 107.497 | 552.2 | 825.4 | 5.3 | 9856 | 0 |
| 5 A | 51.950 / 104.329 / 104.785 | 542.5 | 805.5 | 3.9 | 9824 | 0 |
| 6 B | 36.522 / 72.880 / 74.265 | 501.1 | 563.5 | 3.4 | 9664 | 0 |

B passed. Median p99 fell 30.9%, from 107.497 to 74.265 ms. The ranges were
104.785–132.393 ms and 73.925–74.433 ms. Median p50 fell from 52.735 to
36.799 ms. A separate run with migration 0023 and the integrated changes
gave 42.060 / 85.256 / 87.157 ms, 9936 KiB peak RSS, zero errors and 4.9 ms
cleanup. A subsequent build also supplied parameter types with
`query_typed_opt` in lease and authentication queries and reused the checked
session ID on Arena admission. Its 32-match run with migration 0023 gave
36.879 / 74.094 / 74.522 ms, 9968 KiB peak RSS, zero errors and 4.0 ms
cleanup. After pipelining six statement preparations before the game lock,
another 32-match run recorded 608 acknowledgements from 64 sockets,
36.498 / 73.681 / 74.742 ms, 10528 KiB peak RSS, zero errors and 4.6 ms
cleanup. These follow-up runs cannot isolate the additional changes.
Other work shared the host. Short closed-loop trials cannot establish
sustained player capacity or fixed-clock timing.

## Compare waiting times for two-player parties

Run the [queue simulator](../tools/matchmaking.py) from the repository root
with Python 3.11+ and the PostgreSQL 16 tools. It compares the two [team
queues](team-game.md) and checks a small example on a local server.

```sh
cargo build --locked
python3 -B tools/matchmaking.py
```

Expect `Matchmaking OK, repeatable stream and both hand traces verified on PostgreSQL`.
The test removes its temporary cluster. A mismatch in the hand example, a
different replay, a lost or duplicate party, an invalid pair or more than
512 waiting tickets stops the check.

Seed 77 generates 1,800 two-player parties over 1,800 simulated seconds.
The east, west and rare regions have probabilities of 65%, 33% and 2%.
Each player has 0–30 wins. Party RTT is 1–150 ms. One quarter of arrivals
on average attempt cancellation after 5–90 seconds. At equal times, expire
five-minute tickets first, then cancel, then process arrivals in input order.
Each party joins once. An arrival selects the oldest compatible ticket in
the same region. FIFO ignores the simulated scores and RTTs. The measured
queue allows an RTT gap up to 50 ms. The absolute gap in mean wins can start
at two and grow by two every 30 seconds the older ticket waits, up to ten.

The quality targets for the measured queue were p95 wait at most 120 seconds,
at most 10% of arrivals without a pair and a smaller p95 rating gap than FIFO.
The report flags missed targets separately from correctness failures.
Wait includes both matched parties, including the new arrival's zero wait.
Gaps count once per pair. The middle two samples are averaged for an even
median. P95 uses nearest rank.

| Policy / region | Pairs | Wait median / p95 (s) | Unpaired | Waiting / cancelled / expired | Rating gap p95 | RTT gap p95 (ms) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| FIFO / all | 896 | 0 / 5 | 8 | 1 / 6 / 1 | 17.5 | 118 |
| Measured / all | 864 | 0 / 51 | 72 | 12 / 59 / 1 | 4 | 47 |
| FIFO / rare | 9 | 1.5 / 141 | 5 | 0 / 4 / 1 | 13.5 | 103 |
| Measured / rare | 8 | 15 / 283 | 7 | 1 / 5 / 1 | 9.5 | 49 |

The measured queue met the overall targets. In the rare region, **7 of 23
parties had no pair** and p95 wait reached 283 seconds. This small sample
cannot predict an actual region's demand. The simulator records the first
failed filter per candidate comparison. In the measured run, 9,230 candidates
were skipped for region, 3,579 for RTT and 3,239 for rating. A ticket can be
skipped repeatedly. Those counts do not measure refused API requests.

Only the separate 18-party example uses real HTTP and PostgreSQL. Players earn
scores in local duels. The test adjusts ticket timestamps to simulate waiting.
Expected pair order is `AB CD EF GH LM NO YZ` for FIFO and `AC BE DG FH LM NO`
with measurements, where F and H omit RTT. I cancels and Q remains queued.
J and K expire in both runs, Y and Z also expire with measurements. A mismatch
here warrants checking the first differing pair and the older ticket's age.
