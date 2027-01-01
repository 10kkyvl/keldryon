---
name: keldryon-arena
description: Run Keldryon real-time matches and verify dedicated game server handoff, worker placement and one-time result settlement.
license: Apache-2.0
---

# Dedicated game servers

For Keldryon `vX.Y.Z`, check the server tag and look for `SHA256SUMS` on [GitHub Releases](https://github.com/10kkyvl/keldryon/releases). Use [SDK packages](https://10kkyvl.github.io/keldryon/docs/packages/), `docs-en.md` and `skills-en.zip` from that release. If packages are pending, use source from the same commit.

Start in the matching checkout with [the race guide](https://10kkyvl.github.io/keldryon/docs/arena/). Separate the standalone simulation from the database-backed dispatcher. Use only isolated local processes with synthetic players.

1. Run `cargo build --locked` and `cargo xtask arena`. Check two real WebSocket seats, one-use tickets and the fixed clock. Use `cargo xtask arena --isolation` for bounded resource checks.
2. Read docs/dispatch.md, api/dispatch.json and xtask/src/clients/arena/dispatch.rs before integrating a worker. The trusted dispatcher supplies the assignment via stdin. Keep server credentials out of clients and logs. Never run an executable supplied by a player.
3. With PostgreSQL 16 tools, run `cargo xtask match-cost` to check handoff and a single award on replay. For regional placement run `cargo xtask cluster`. Verify drain stops new placement and check the current ownership generation.

Report the worker outcome, player observations, committed reward and any skipped checks separately. Local timings cannot establish hosted capacity.

Guest v2 reservations cover relay rooms only. Use `cargo xtask match-recovery` with local PostgreSQL for Sparks and Stride. Arena uses its own assignment and result flow.

Test `cargo xtask arena-clients --engine godot` with PostgreSQL 16 and all five clients. For an interrupted launch, inspect `admin.assignment` and retry the identical `admin.assign` only while pending. Run `cargo xtask assignment` for loss on both sides of commit. For a resumable race use the API listener with `KELDRYON_ARENA_RESUME=1` or `fixed`, the current player session and `cargo xtask arena-rejoin`. Reconnect both seats after takeover and verify `match.get` and a single award.

For concurrent API races, build in release mode and run `cargo xtask arena-load` with local PostgreSQL 16. Report simultaneous sockets, p99, errors and awards separately. For a different game, read the [Rust rules guide](https://10kkyvl.github.io/keldryon/docs/custom-rules/), build the debug server and run `cargo xtask custom-rules` and `cargo xtask team-game`. Check each participant's history and one award per winner after restart. Only compile trusted code.
