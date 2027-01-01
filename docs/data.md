# Profiles and named objects

The [RPC contract](../api/data.json) defines all request and response fields.
Send JSON objects to `POST /v1/rpc/<operation>` with `Content-Type: application/json`
and an account access token in the `Authorization: Bearer <token>` header.
Even public reads require a signed-in account. Use synthetic game data only.
The server derives the caller from the session and checks the requested
`owner_id` against that account. A room guest ID grants no rights here.

## Read and write

Each account has one private profile and up to 128 named objects.
The following examples use a synthetic account with ID 7.

| Operation | Request | Success (HTTP 200) |
| --- | --- | --- |
| profile.put | `{"owner_id":7,"version":0,"data":{"level":1}}` | `{"owner_id":7,"version":42,"data":{"level":1}}` |
| profile.get | `{"owner_id":7}` | Current profile in the same response format |
| profile.delete | `{"owner_id":7,"version":42}` | `{"deleted":true}` |
| object.put | `{"owner_id":7,"name":"badge","version":0,"data":"bronze","public_read":true}` | `{"owner_id":7,"name":"badge","version":43,"data":"bronze","public_read":true}` |
| object.get | `{"owner_id":7,"name":"badge"}` | Current object in the same response format |
| object.list | `{"owner_id":7,"limit":1}` | `{"items":[{"name":"badge","version":43,"public_read":true}],"next":null}` |
| object.delete | `{"owner_id":7,"name":"badge","version":43}` | `{"deleted":true}` |

A put with version zero creates only if absent. To replace a record, pass its
current positive version and the full new data. For example, send
`{"owner_id":7,"version":42,"data":{"level":2}}` to `profile.put` instead of
deleting the example profile. Each successful write returns a fresh positive
version. Versions are opaque, can skip numbers and survive server restarts.
The API stores only the current value. A delete requires its current version.
If two clients replace or delete the same version, at most one succeeds.
For single-object writes, read again after a conflict or lost response before deciding what to write.

Only the owner can read a profile or write any record. Each object put sets
`public_read` anew. Omission makes it private, including on replacement.
Anyone signed in can read a public object's name, version and data. Revocation
cannot retract data already received.

Listing returns only accessible object metadata in ascending ASCII name order.
Pass `next` as `after` to continue after the last name. Start with `after` omitted
or empty. Stop when `next` is null. Each page reflects current visibility and
may change between requests. The default page size is 20, range 1–32.

## Atomic saves

`object.batch` applies 1–8 distinct named object changes in a single
transaction. Each item uses the same fields, ownership and version rules as
`object.put` or `object.delete`. The `puts` array is required and may be empty.
The `deletes` array is optional. All keys must belong to the authenticated
account. The total compact UTF-8 size of all `data` values is at most 8192
bytes. The individual 4096-byte bound and the 16 KiB HTTP body limit still
apply. This operation cannot write profiles, inventory, awards or the wallet.

For example, to create one object, replace another and remove a third, send

```json
{
  "request_id": "d46fc1d6cad34273b90015722acba8e9",
  "puts": [
    {"owner_id":7,"name":"zone","version":0,"data":"north"},
    {"owner_id":7,"name":"progress","version":48,"data":{"level":3}}
  ],
  "deletes": [{"owner_id":7,"name":"draft","version":49}]
}
```

A successful reply such as
`{"request_id":"d46fc1d6cad34273b90015722acba8e9","versions":[57,58]}`
confirms every change, including deletions. Versions correspond to the
`puts` array in order. A delete-only request returns `versions: []`.
Deletes release slots before creates. Any stale version, missing delete,
duplicate key, invalid value, foreign key or quota failure aborts the entire
save. Concurrent batches serialize on the owner row before taking object
locks, even when their input orders differ.

Choose 16 random bytes encoded as 32 lowercase hex characters for each new
`request_id`. Retain the complete request until the outcome is known.
After a timeout, lost response or server restart, sign in as the same owner
and resend the unchanged request with the same ID. A committed save returns
the original versions even after later writes or deletions. An uncommitted
save is attempted against current state. Reusing a committed ID with a
different request returns 409 `conflict`. Array order and omitted fields
matter. The server hashes the compact parsed JSON with sorted object fields.
Use a new ID for any revised save.

For one consistent read, call `object.get_many` with
`{"owner_id":7,"names":["zone","progress"]}`. Supply 1–8 unique names.
The `items` array contains full `object.get` records in the requested order
from one PostgreSQL statement. If any record is missing or private to
another player, the entire read returns 404. Compare current versions with
the receipt to detect subsequent edits.

### Independent save slots

The [TypeScript helper](../sdk/slots.ts) stores three private objects per
slot. A client can use separate slots for two characters, workspaces or
control presets. The server sees ordinary object names such as
`slot.first.position`. The example uses a user-selected position, an
appearance preference and a control layout. Players can edit all three
through ordinary object calls. Keep authoritative positions, entitlements
and rewards in server-owned state.

With a signed-in `player` client and its account `id`, create a slot once,
then load a consistent snapshot before editing it.

```ts
import { prepareSlot, loadSlot } from "./sdk/slots.ts";

const first = prepareSlot(id, "first", {
  position: { x: 2, y: 3 }, appearance: "teal", layout: ["left", "right"],
});
await player.call("object.batch", first);
const current = await loadSlot(player, id, "first");
const edit = prepareSlot(id, "first", { ...current.data, appearance: "blue" }, current);
await player.call("object.batch", edit);
```

Use a different slot name for the second character. Names accept 1–32
ASCII letters, digits, hyphens and underscores. All slots share the
128-object account quota. With no other named data, 42 complete slots fit.
Retain the prepared request for a retry. Calling `prepareSlot` again makes
a new ID. On a version conflict, reload the slot and reconcile the edit.
A missing part causes a 404. The helper checks stored field types and
rejects public parts. It cannot prevent an owner from changing visibility
or deleting a part outside the helper. The [two-slot SDK test](../sdk/slots.mjs)
changes one part in a second session and verifies that a stale save changes
neither the remaining parts nor the other slot.

## Limits and errors

Use positive integer owner IDs and integer versions through 9007199254740991.
Object names are case-sensitive, 1–64 ASCII letters, digits, hyphens, underscores
or periods. A profile requires a JSON object. Named objects accept any JSON
value, including null. Each `data` value may use up to 4096 UTF-8 bytes in the
server's compact JSON encoding and 16 nested containers. Numeric magnitudes
must be at most 9007199254740991. Fractional values use floating-point precision.

Errors have the form `{"error":"conflict"}`.

| HTTP | Code | Meaning |
| --- | --- | --- |
| 400 | invalid_input | Malformed shape, unexpected field, invalid name, size, depth or number |
| 401 | unauthorized | Missing or invalid access token |
| 403 | forbidden | Another account's profile or attempted write to another account |
| 404 | not_found | Missing record on read, private object hidden from requester or unknown operation |
| 409 | conflict | Duplicate create, stale version, previously deleted record or changed batch using a committed ID |
| 409 | object_limit | No space for a new name. Delete an object to release a slot |
| 413 | too_large | Request exceeds the 16 KiB HTTP body limit |
| 415 | json_required | Wrong or missing content type |
| 503 | database_disabled / unavailable | Persistent API disabled or unable to complete the operation |

## Persistence and deletion

Apply [migration 0003](../migrations/0003_data.sql) after accounts. Its composite
primary key uses the empty name for the private profile. Creation locks the
owner row before checking capacity. Updates and deletes match the owner, key
and version in one SQL statement. The shared PostgreSQL sequence issues a
fresh version even after deletion and recreation. Migration replay preserves
the sequence and existing rows. Keep it with the data during backups and
restores. A restored older snapshot can invalidate client assumptions. Discard
cached versions and read again after a restore.

[Migration 0013](../migrations/0013_objects.sql) stores one receipt per
successful batch with the owner ID, request ID, SHA-256 request digest and
issued versions. Receipts contain no object payloads. They survive object
deletion and stay in backups. There is no automatic pruning. Storage grows
with successful saves until account or database deletion. A restore to an
earlier snapshot also rolls back receipt history. Reconcile saved state
before resuming writes after a restore.

Object rows persist until replacement, explicit deletion or deletion of the parent
account, which cascades to its rows. PostgreSQL logs, backups and previous
recipients may retain copies. Keep payloads and credentials out of logs.
For rollback, stop writes and restore the compatible pre-migration backup with
its server version. This discards subsequent changes. Preserve a separate
backup of the current state first.

Build with `cargo build --locked`, then run `python3 tools/alpha.py data`
with local PostgreSQL tools for the
[synthetic scenario](../tools/scenarios/data.py). It checks competing sessions,
stale writes after recreation, access control, visibility changes, pagination
and concurrent creation at the quota. It also races reversed batch orders
and interrupts a client after the first response byte, then checks the save
and receipt after restart. Run `python3 tools/alpha.py sdk` for the
[SDK snapshot and replay checks](../sdk/objects.mjs).
To check profile restart persistence, save a
profile and its version, restart the game server on the same disposable
database, sign in again and compare the complete `profile.get` response.

## Export one player and preview cleanup

The [owner tool](../tools/player_data.py) reads one synthetic account on a trusted local [Compose installation](operations.md) with schema 25. Use Python 3.11+ on Unix, the original Compose project settings and the same exported `APP_DB`. The default database is `keldryon`. Keep the database container running. Confirm the account ID with the owner before proceeding. This tool has database access and belongs outside the game client.

From the project root set `player` to the numeric account ID and `private_dir` to an existing owner-only directory (0700) outside the checkout. Preview prints counts and decisions without changing the database.

```sh
python3 -B tools/player_data.py preview "$player"
```

Export creates a new private file (0600) and prints its SHA-256 digest. Choose a fresh path each time. Keep the digest separately in a trusted location. Verification works offline.

```sh
archive="$private_dir/player.jsonl"
checksum="$(python3 -B tools/player_data.py export "$player" "$archive")" &&
    python3 -B tools/player_data.py verify "$archive" "$checksum"
```

Expect `Player archive OK`. Compare a second export against the first digest on unchanged data. Each read uses a separate read-only snapshot. New activity between calls can change the digest. On failure check the selected project, account, schema, permissions and free space before trying a new filename.

The file is unencrypted UTF-8 JSON Lines. A format and account header precedes typed rows and a final completion marker. Rows include saves (an empty name means profile), batch receipts, linked providers, social counts, notification state, memberships, the player's own messages, match outcomes, awards and items. The tool omits credential fields, hashes, moderation reports and other players' names, saves and messages. **Review the contents privately before sharing.** The player's own text and JSON can contain anything they entered. Follow the [privacy notice](../PRIVACY.md) and decide when to remove local exports.

### Read the cleanup preview

| Field | Proposed treatment |
| --- | --- |
| `remove` | Remove credentials, sessions, proofs, identity links, saves and receipts, the player's preferences, inbox, invitations, friendship pairs and memberships in groups they do not own. |
| `retain` | Disable the account and replace its name. Keep its numeric ID for match history, team and tournament results, standings, ledger and item links. Others' notifications and preferences remain. Disabling a player can change live ranks. |
| `owner_review` | Decide how to transfer leadership, handle parties, lobbies and queues, and retain or redact shared messages, related reports and administrative history. Reports have no reporter ID. These rows stay during the rehearsal. |
| `monitoring`, `copies` | Project metrics and incident history remain. Review logs, old exports and backups separately. Restoring an old copy can bring back credentials and deleted records. |

The owner decides retention periods. There is no command to apply cleanup to an installation. To rehearse with the [PostgreSQL 16 tools](../CONTRIBUTING.md) and no Docker, run

```sh
cargo build --locked
python3 -B tools/player_data.py --test
```

Expect `Player data OK`. The [test](../tools/test_player_data.py) compares two exports, rejects a changed file and checks the source tables. Only a disposable clone receives two cleanup passes. A fresh server verifies the remaining player's balance, awards, match results, saves, messages and other friendship.
