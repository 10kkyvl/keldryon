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
