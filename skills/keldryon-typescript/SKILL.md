---
name: keldryon-typescript
description: Connect a Keldryon TypeScript or Node client to guest rooms, account RPCs and versioned saves. Use for client integration or retry behavior.
license: Apache-2.0
---

# TypeScript clients

For Keldryon `vX.Y.Z`, check the server tag and look for `SHA256SUMS` on [GitHub Releases](https://github.com/10kkyvl/keldryon/releases). Use [SDK packages](https://10kkyvl.github.io/keldryon/docs/packages/), `docs-en.md` and `skills-en.zip` from that release. If packages are pending, use source from the same commit.

Use the matching Keldryon checkout. Read [the SDK guide](https://10kkyvl.github.io/keldryon/docs/sdk/) and sdk/index.ts. Keep requests on a trusted local origin. Never put a secret in code, URLs, logs or replies.

- For rooms use Node 26 and sdk/guest.ts. Mirror sdk/guest.mjs. In v1 obtain a fresh ticket for each upgrade, wait for hello, join before sending, and close the client in cleanup. A guest ticket cannot authorize an RPC.
- For persistent state start from docs/api.md, api/*.json and sdk/operations.ts. A question mark on a field permits omission. On a type it permits null. Preserve object versions and reuse the same request ID only for the same idempotent write.
- After an ambiguous write, read the committed state before retrying. For conflicts reload the object. Use SDK routing only with a trusted local map. Keep operator credentials out of player code.

Build with `cargo build --locked`. Check `python3 -B tools/guest.py` for guest flows. For persistent scenarios use `python3 -B tools/alpha.py sdk` with disposable PostgreSQL 16. Report type checks separately from live responses and identify which side effects were verified.

Use the named method for new code, for example `player.profile.get({owner_id: id})`. Existing `call` transports still work. Run `python3 -B tools/examples.py --sdk ts` after building to verify a profile, or use `--replay ts` for a batch.

For v2 run `python3 -B tools/examples.py --resume ts`. Use `openRecoverableGuest(port)`, read the echo and replace the client with `await guest.resume()` after a disconnect. Retry within 15 seconds. If `gap` is true, fetch full game state.

Use the Arena module with `python3 -B tools/arena_clients.py ts`. Keep the player session separate from the worker ticket and use a trusted server map. Run `python3 -B tools/player_session.py ts` to test expiry at a blocked save and a notification wait without hidden writes.

Use `playerClient(origin, token)` and `openGuest(origin)` with an HTTPS origin on Node 26. Set a private CA before Node starts. Check `routedMove` with a trusted map of HTTPS origins. Keep numeric loopback ports in a separate map. On an unknown outcome, read the state before the player's next decision.
