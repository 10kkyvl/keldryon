---
name: keldryon-start
description: Install and run Keldryon locally, verify guest WebSocket rooms and diagnose local startup errors. Use for first setup or room isolation checks.
license: Apache-2.0
---

# First room

For Keldryon `vX.Y.Z`, check the server tag and look for `SHA256SUMS` on [GitHub Releases](https://github.com/10kkyvl/keldryon/releases). Use [SDK packages](https://10kkyvl.github.io/keldryon/docs/packages/), `docs-en.md` and `skills-en.zip` from that release. If packages are pending, use source from the same commit.

Find the repository root with Cargo.toml, src/demo.rs and docs/install.md. For a new checkout, follow [installation](https://10kkyvl.github.io/keldryon/docs/install/). Check Git, stable Rust and Cargo before building. Use only synthetic data on loopback.

1. Run `cargo run --locked -- demo` from that root. Expect three guests, two rooms, A's hello delivered to B, C isolated and zero remaining tasks and rooms. Verify all of these in the output. This process stops by itself.
2. For a long-running server, start `cargo run --locked` and check `curl -fsS http://127.0.0.1:7350/healthz` separately. An occupied port can be avoided with `KELDRYON_PORT=0`. Substitute the printed port. Stop only the process you started.
3. For a protocol question, compare docs/protocol.md with fixtures/v1/room.json. Use `cargo test --locked fixtures` to check real frames. Keep the ticket lifetime, idle timeout and absolute guest deadline distinct.

Stop before using real credentials, opening public listeners or changing an existing database. Report commands, observed checks, cleanup and any missing prerequisites.

Use `python3 -B tools/guest.py` with Node 26 for v2 disconnects. A 4002 close revokes the seat. Start over with a fresh ticket. Check optional server limits with `python3 -B tools/admission.py` and local PostgreSQL.

For operator diagnostics use `KELDRYON_METRICS=1` with PostgreSQL and the owner credential. Check `/metrics` on loopback and `python3 -B tools/metrics.py` for bounded series. The debug smoke test `python3 -B tools/soak.py --smoke` is separate from the ten-minute release run.

Before a listener starts, run `cargo run --locked -- doctor`. Separate port conflicts from schema errors. Never migrate an existing game automatically. For a local Go SDK trial use `python3 -B tools/first_game.py` with Go 1.26 and PostgreSQL 16 tools. For a candidate, verify previous clients and the component report before describing it as tested. For Unity use keldryon-unity. Use the v0.4.0 source package or look for `keldryon-unity.tgz` in `SHA256SUMS` on later releases.

For a closed network pilot keep the API listener private and run the [gateway drill](https://10kkyvl.github.io/keldryon/docs/gateway/) on disposable data. Back up before schema 25. An SSH worker drill requires a separately authorized test host.
