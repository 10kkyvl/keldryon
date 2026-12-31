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
