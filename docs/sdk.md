# TypeScript clients for local RPC and guest rooms

For a networked game, configure [HTTPS, WSS and trusted node addresses](gateway.md). Numeric port examples run on loopback.

For a separate project, [install an SDK from GitHub](packages.md). The steps below use the source checkout.

The [client](../sdk/index.ts) covers all persistent RPC operations. Use Node 26
with its built-in TypeScript support and Fetch. No package installation, build or
runtime dependencies are needed. Run from the repository root. Keep the server
and SDK on the same machine and use synthetic accounts on a disposable database.
For Godot 4.8 see the [generated client and two-player scene](godot.md).

## Named RPC methods

The same client accepts `player.profile.get({ owner_id: id })` and `player.call("profile.get", { owner_id: id })`. Both validate the same request and response. Public, player, administrator and dedicated server clients expose their own methods. The SDK stops reading after 4 MiB. A malformed UTF-8 reply is `invalid_response`. If the connection breaks during a write, verify state before retrying.

From a checkout with [the database tools](clients.md), run `python3 -B tools/examples.py --sdk ts` after building. Use `--replay ts` for a repeated save and `--rotation ts` for interrupted storage.

## Guest rooms without PostgreSQL

Run the [complete Node example](../sdk/guest.mjs) on a temporary loopback
listener with Node 26.8.2 and Python 3.11+. The first command builds the Rust
server. The second checks mock failures and replays [the full v1 conversation](../fixtures/v1/room.json)
on three independent guest connections. The optional last command also waits
31 seconds to present a genuinely expired ticket.

```sh
cargo build --locked
python3 -B tools/guest.py
python3 -B tools/guest.py --expired
```

For an existing local guest server, run the following ES module from the
project root with its port as the first argument.

```ts
import { openGuest } from "./sdk/guest.ts";

const port = Number(process.argv[2]);
const host = await openGuest(port);
try {
  host.send({ op: "create" });
  const joined = await host.next();
  if (joined.event !== "joined") throw new Error("Create failed");
  const peer = await openGuest(port);
  try {
    peer.send({ op: "join", room: joined.room });
    if ((await peer.next()).event !== "joined") throw new Error("Join failed");
    host.send({ op: "say", room: joined.room, text: "hello" });
    const [echo, received] = await Promise.all([host.next(), peer.next()]);
    if (echo.event !== "message" || received.event !== "message" ||
        received.from !== host.id || echo.text !== received.text) {
      throw new Error("Delivery failed");
    }
    peer.send({ op: "leave" });
    if ((await peer.next()).event !== "left") throw new Error("Leave failed");
  } finally {
    await peer.close();
  }
} finally {
  await host.close();
}
```

The [guest module](../sdk/guest.ts) requests a new ticket and performs one
[HTTP upgrade](../sdk/upgrade.mjs) per call. Node's WebSocket handles framing.
The Node 26 dispatcher interface allows a bearer header and suppresses an
automatic second attempt after HTTP 401. Browser WebSockets are unsupported.
The six-second admission deadline ends at the first hello. A rejected ticket
(expired, invalid or spent) gives `GuestError.code === "invalid_ticket"`.
A server close with 4001 gives `session_expired`. Without a close frame the
result can be `transport`. Call `openGuest` again for a fresh identity.

Use one `next()` consumer. A second pending read fails with `busy`. Commands
return immediately. Consume server events including recoverable `error`
packets in order. Earlier messages may precede `left`. A later message for
a departed room ends the session with `invalid_response`. The client
disconnects on overflow of 16 unread events and refuses sends above 64 KiB
of buffered output. Both cases use `overflow`. A local `close()` discards
unread events, rejects a pending read with `closed`, releases handlers and
can be repeated. There is no automatic reconnect or replay. See the
[guest deadlines and limits](protocol.md). Keep tickets, room codes and
payloads private.

## Read a profile

With a local server running on IPv4 loopback and its database enabled, import the
SDK from an ES module at the project root. Supply the port from the server startup
event and the name and secret of an existing test account.

```ts
import { publicClient, playerClient, RpcError } from "./sdk/index.ts";
import type { Output } from "./sdk/index.ts";

async function readProfile(port: number, name: string, secret: string) {
  const login = await publicClient(port).call("auth.login", { name, secret });
  const player = playerClient(port, login.token);
  const key = { owner_id: login.id };
  try {
    const profile: Output<"profile.get"> = await player.call("profile.get", key);
    return profile;
  } catch (error) {
    if (error instanceof RpcError && error.status === 404 && error.code === "not_found") {
      return null;
    }
    throw error;
  } finally {
    await player.call("auth.logout", {});
  }
}
```

To create an account, call `publicClient(port).call("auth.register", { name })`
with a unique test name. Save the returned secret securely before using the token.
An initial profile write uses `player.call("profile.put", { owner_id: id, version: 0, data: { level: 1 } })`.
Use the returned version for replacements. See [accounts](auth.md) and [storage](data.md)
for limits, rotation, recovery and retention.

For a multi-part save, [prepare a private slot](../sdk/slots.ts) and keep
the same request object and request ID across retries. The [slot example](../sdk/slots.mjs)
shows how to reload all parts after a version conflict. For notifications,
create an [Inbox](../sdk/inbox.ts) per session. Append normal pages and replace
the displayed list on a reset. Close the inbox when switching sessions.

## Client boundaries

| Factory | Operations | Credential |
| --- | --- | --- |
| `publicClient(port)` | `auth.register`, `auth.login`, `auth.login_external` | No bearer header |
| `serverClient(port, serverToken)` | `server.started`, `server.result` | One allocation token |
| `playerClient(port, token)` | All other player operations | Account session token |
| `adminClient(port, key)` | Operations starting with `admin.`, including [capacity controls](budget.md) | Authorized operator key |

Each client restricts operation names both at compile time and at runtime.
Create a fresh player client on login or rotation. A client holds its bearer in
memory until released. Keep the operator key in a separate trusted process.
Never log credentials, response bodies or request payloads.

The SDK posts JSON to `http://127.0.0.1:<port>/v1/rpc/<operation>` with a six-second
deadline. It refuses redirects, omits cookies and does no automatic retries.
A lost response can still mean a committed write. Re-read current state before
retrying a write. A lost registration or rotation response can prevent recovery.

## Types and failures

Use `Operation`, `Input<"operation.name">` and `Output<"operation.name">` with a
literal operation name. Empty requests take `{}`. The SDK checks serialized
request fields and successful response shapes, including nested arrays, extra
keys, optional fields and nullable values. Omit optional fields instead of passing
`undefined`. A `json` field accepts the recursive `Json` type. Numeric magnitudes
must be at most `Number.MAX_SAFE_INTEGER`, including inside nested JSON in both
directions. Fractional values use floating-point precision. The server enforces
domain constraints such as the object requirement for profile data.

Catch `RpcError` and inspect `status` and `code`. Known server errors preserve the
HTTP status and error code. A missing HTTP status is represented by zero.
Local input failures include `invalid_port`, `invalid_credentials`,
`invalid_operation` and `invalid_input`. Network failures and refused redirects
produce `transport`. A connection lost while reading the body preserves the HTTP
status, even 200. The write may have committed. A deadline produces `timeout`.
Malformed JSON, unexpected
success shapes and unknown error envelopes produce `invalid_response`.
Exceptions omit raw responses and underlying network error details.

## Regenerate and verify

The [generator](../sdk/generate.py) reads all JSON files in `api/` and writes
[operations.ts](../sdk/operations.ts) in deterministic order. It also writes the [Godot models and RPCs](../sdk/operations.gd).
Both clients validate the same definitions. The [v1 compatibility gate](compatibility.md)
runs before either file is written. After a contract change run
`python3 -B sdk/generate.py`. Review client scopes and the server error code list
when adding public routes or new errors.

Use Python 3.11+, Node 26 and TypeScript 7 for the checks below. The first three
check generated files, compile positive and negative type examples without
emitting JavaScript, and exercise Fetch against a local test server.

```sh
python3 -B sdk/generate.py --check
tsc --project sdk/tsconfig.json
node --test sdk/test.mjs sdk/compat.mjs
```

With [local PostgreSQL tools](../CONTRIBUTING.md) available, the following
commands run the [Node smoke test](../sdk/smoke.mjs) against the compiled Rust
server and a new temporary database. It checks an owner round trip, another
player's rejected read and write, an unchanged owner view and rejection after
logout. A separate administrator client checks the resource quote, cap, replay
and over-budget refusal. The runner supplies the port and passes a disposable
operator token on standard input. The same run checks atomic object writes
and a full match with the installed v1 client. It removes the temporary cluster on exit.

To locate a running match, call `match.route` on a known local instance before
a write. Compare the returned `owner` with `node`. After a `not_owner` conflict,
check the committed match version and route again. The client never retries a
mutation on its own. Read [ownership and failure handling](failover.md) and
[capacity controls](budget.md) before using several processes.

```sh
cargo build --locked
python3 -B tools/alpha.py sdk
```

## Routing a move

Use [routedMove](../sdk/routing.ts) for a versioned counter move across known workers. Pass a trusted map from the current opaque process IDs to HTTPS origins or a separate map of loopback ports, one starting ID, a player token, the normal move input and optionally a total timeout in milliseconds (1–15000, default 6000). Obtain the map from your own launcher. Refresh it after a process restart. A player must never receive a registry administrator key.

```ts
import { routedMove } from "./sdk/routing.ts";

const nodes = new Map([[firstId, firstPort], [secondId, secondPort]]);
const { snapshot, source } = await routedMove(nodes, firstId, token, {
  match_id: matchId, version: lastVersion, take: 1
});
```

The helper checks the responding node ID, follows at most six attempts within one deadline and refuses unknown destinations and cycles. After an uncertain write it reads the committed state. HTTPS routing returns an unchanged live version as `outcome_unknown`. The legacy loopback helper can retry once with the original version. A changed or terminal snapshot is returned with source `snapshot`. It does not prove which client advanced the game. A direct successful response uses source `reply`. If a retired generation sees an unowned match and refuses to claim it, the helper tries the next trusted peer. A `not_owner` rejection leaves the version unchanged. On timeout, `outcome_unknown` or exhausted routes, read the current snapshot before deciding whether to issue a new command.

## Studio and account clients

[Recoverable rotation](auth.md#recoverable-rotation) uses `rotateSecret(port, current, save)` and `resumeRotation(port, pending, save)` from [rotation.ts](../sdk/rotation.ts). Implement durable protected storage for the save callback before enabling this path. The [test](../sdk/rotation.mjs) simulates storage errors and discarded responses with an in-memory store.

Use `serverClient(port, serverToken)` only in the trusted [dispatcher](dispatch.md). It exposes `server.started` and `server.result`. Godot uses the separate `server` scope for these calls. Keep the dispatcher and owner credentials out of client builds.

## Resume a guest room

With Node 26, run `python3 -B tools/examples.py --resume ts` after `cargo build --locked`. The [example](../sdk/examples/resume.mts) expects `resume=ok`. Both guests use `openRecoverableGuest(port)` from the guest module. Wait for `joined` before sending `{ op: "say", room, text, seq: guest.nextSequence }`. Read your own echo before the next send.

On a transport loss use `guest = await guest.resume()`. For a deliberate interruption, first call `await guest.close()`. The replacement restores your ID and reads from the last cursor consumed by `next()`. If `guest.gap` is true, ask the game for a full snapshot. The relay stores only a short history. Compare the pending sequence with `guest.nextSequence` before deciding to resubmit the same command. Use `leave` and wait for `left` to give up the seat.

A `still_connected` response means the previous socket is being released. Retry only while the reservation is valid. For `rate_limited` wait 10 seconds. On `invalid_resume`, `queue_full` or `session_expired`, start over. See [the wire contract](protocol.md).

## Play an Arena match

Run the [Node example](../sdk/examples/arena.mts) from the repository root with Node 26, the [Lua SDK dependencies](lua.md) for the opponent and [PostgreSQL 16 tools](clients.md).

```sh
cargo build --locked
python3 -B tools/arena_clients.py ts
```

Expect `ts + lua worker arena=ok`, followed by both players swapping lanes and playing on both API clocks. The launcher creates and removes its own database.

Import `openArena` from `@keldryon/sdk/arena` or `./sdk/arena.ts`. After [dispatch](dispatch.md), pass the result of `await player.arena.ticket({ match_id })` to `await openArena(match_id, ticket, ports)`. Use a trusted `Map<string, number>` of logical names to loopback ports. Read the first snapshot with `await arena.next()`, call `arena.send(true)` and read until `terminal`. Check `winner_id` in that snapshot and confirm the recorded result with `player.match.get({ match_id })` after settlement.

On the [resumable API](arena.md), open or resume with `await openActiveArena(port, token, match_id)`. When `state.ready`, use `arena.send(true, state.accepted[state.seat] + 1)`. Both open functions accept an optional last `AbortSignal`. Calling `arena.close()` cancels a pending read with `cancelled`. A broken connection gives `transport`. An expired ticket window gives `ticket_expired` at the RPC. A standalone socket cannot resume.

## Try the optional Unity client

Use a source checkout. The experimental `sdk/unity` package generates public and player RPCs for one local server from `api/*.json`. It is separate from the five release SDKs. Use only disposable accounts. The C# client accepts an IPv4 loopback port and keeps the access token in memory.

### Run the C# checks

From the repository root, use Python 3.11+, .NET SDK 10 with its bundled Newtonsoft.Json, [PostgreSQL 16 tools](clients.md) and Godot 4.8. Set `GODOT_BIN` to the Godot executable.

```sh
cargo build --locked
python3 -B tools/unity.py --engine "$GODOT_BIN"
```

Expect `.NET + Godot OK`. Both players read version 6 and the second player's win. The script verifies one reward in PostgreSQL. In a separate game it cancels a C# call after the server commits a move, then checks one RPC and one version change. The temporary database is removed on exit. Use `python3 -B tools/unity.py --types` for offline C# fixtures and a simulated delayed response alone. Neither command runs the Unity Editor.

### Play in Unity

1. Target Unity 2022.3 LTS on desktop. In Package Manager choose **Add package from disk** and select `sdk/unity/package.json`. The package requires `com.unity.nuget.newtonsoft-json` 3.2.1. Import its **Sparks** sample. Add `SparksScene` to an active object in an empty scene and keep port 8031 free.
2. After building the server, run `python3 -B tools/unity.py --scene --engine "$GODOT_BIN"`. When the terminal says `Godot queued`, enter Play mode within 60 seconds. Look for `Sparks v6 won` in Unity and a successful database check in the terminal. For a player build, save the scene, include it in the desktop build and launch it on the same machine at that prompt. Restart the drill for each attempt.
3. To check cancellation, repeat the drill and unload the scene while an RPC is pending. The object must receive no late update or exception. Stopping early interrupts the game, so the peer will time out. The scene captures `destroyCancellationToken` before the first await and checks cancellation before changing the object. A cancelled write can still commit. On return, read `match.get` using the saved match ID before deciding on another move.

When updating, use the package and server from the same checkout and reimport the sample. For schema changes run `python3 -B sdk/generate_unity.py`, then `python3 -B sdk/generate_unity.py --check` and repeat both checks. Edit the generator instead of `Runtime/Operations.cs`.
