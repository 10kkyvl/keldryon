# Keeping installed v1 clients working

The reference is the 0.2.0 client before the current additions. The [RPC
snapshot](../fixtures/compat/v1/rpc.json), [installed client](../fixtures/compat/v1/index.ts),
its types and package metadata, and the [guest conversation](../fixtures/compat/v1/room.json)
are frozen together. [Compatibility checks](../tools/compat.py) pin their byte
digests separately. Regeneration never writes the reference. Changing a
digest is a visible policy change requiring review. A contributor who edits
both the checker and its pins can change the policy.

Run these checks from the project root before rebuilding clients.

```sh
python3 -B tools/compat.py --test
python3 -B sdk/generate.py --check
node --test sdk/compat.mjs
cargo test --locked fixtures
```

Both generation modes check v1 before writing SDK or review files. The first
incompatibility names the operation or field, for example
`match.move.input.take`, `lobby.get.output.members[].present` or
`guest[6].expect.from`. Guest indices start at zero. The guest fixture must
retain the original ordered steps, including invalid commands and exact
rejections. Append new examples after them. The Rust fixture tests exercise
the decoder and real sockets.

| Change | Impact on installed clients |
| --- | --- |
| New independent operation | Allowed |
| Remove or rename an existing operation | Blocked |
| Optional input field or wider accepted input | Allowed if every old input still passes |
| Delete an input field, require a new argument or narrow accepted values | Blocked |
| Extra response field, even optional | Blocked because the installed decoder rejects unknown keys |
| Drop a required result, make it optional or introduce null for a non-null result | Blocked |

These checks recurse through arrays and objects. A field suffix `?` permits
omission. A scalar type suffix `?` admits null. The comparison covers wire
shapes. Semantic changes such as authorization, units, valid ranges, error
codes and deadlines still require explicit tests. The Node control sends an
extra response field from a test server to the frozen decoder.

To exercise a real installed client, build the server and use the
[temporary PostgreSQL setup](../CONTRIBUTING.md).

```sh
cargo build --locked
python3 -B tools/alpha.py sdk
```

The [installed SDK scenario](../sdk/installed.mjs) registers two players, enters
the queue, reads every move through the other player and checks that a stale
final move leaves one award.

## Breaking changes

Keep v1 working while clients migrate. Introduce an explicit new version with
its own contract, migration example and tests for both clients against the same
server. For example, to change a numeric ID to a string, preserve the number
on v1 and expose the string on a separate v2 route. An adapter for existing
safe integer IDs can return `String(old.id)`. Test the maximum safe ID, a
client still using v1, and a client switched back to v1. Do not advertise a
v2 route until implemented. Retiring support requires a separate compatibility
decision and a documented rollback. Restoring the old client should require
no server or data change while v1 is supported.
