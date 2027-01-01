# Local accounts and sessions

Use JSON objects with `POST /v1/rpc/<operation>` and `Content-Type: application/json`. Registration, local login and external login are public. For other player operations send `Authorization: Bearer <token>` with the temporary token. Account IDs survive a restart with the same PostgreSQL database. Guest WebSocket tickets and IDs are independent. The trusted studio backend uses an `identity` grant to issue proofs. The [operation schema](../api/auth.json) gives the exact fields.

| Operation | Request and result |
| --- | --- |
| `auth.register` | Supply a unique `name` matching `[a-z][a-z0-9_]{2,31}` in full. Returns `id`, `name`, `token` and a new long-lived `secret`. |
| `auth.login` | Supply `name` and `secret`. Returns the same `id` and `name` and a fresh `token`. Repeating login creates another session. |
| `auth.me` | Send `{}` to read your account `id` and `name`. |
| `auth.sessions` | Send `{}` to list your live sessions, newest first by session ID. Each has an `id`, a `current` flag, and `created_at` and `expires_at` in Unix seconds rounded down. |
| `auth.revoke` | Send the session `id`, including your own if needed. Returns `revoked: true` when a row was deleted. A missing, previously deleted or foreign ID returns `revoked: false`. |
| `auth.logout` | Send `{}` to revoke the current token. Returns `revoked: true`. Further calls using that token fail with HTTP 401. |
| `auth.rotate_begin` | Supply the current `secret`. Returns `id`, `name`, a proposed `secret` and `expires_at` in Unix seconds rounded down. |
| `auth.rotate_confirm` | Use the same bearer and supply the proposed `secret`. Replaces the secret, revokes all previous sessions and returns `id`, `name` and a fresh `token`. |
| `auth.rotate` | Legacy single-step operation. Supply the current `secret` along with the bearer header. Atomically replaces the secret and all sessions, including the current one. Returns the same fields as registration with new credentials. |

The local secret and bearer token are independent server-generated 32-byte random values encoded as 64 lowercase hexadecimal characters. Save the secret securely when first issued or replaced. The server cannot recover it. Losing the response after registration or legacy single-step rotation commits can lock you out of local login. An external session alone cannot reset the local secret. Never put credentials in URLs, logs or shared screenshots. Use synthetic names on loopback.

Each account has at most eight session rows. On login, expired sessions are discarded and the oldest remaining session is dropped if all eight slots are occupied. Sessions expire after one hour without extension. The server checks the exact database time after acquiring the account lock. An already authorized request may finish after expiry. Revocation, login and rotation wait for existing authorized transactions and serialize on the account. A disabled account cannot log in or use its sessions.

Account and session IDs are separate positive integers up to 9007199254740991. Success returns HTTP 200. Invalid names, fields or out-of-range IDs return 400 `invalid_input`. Missing or invalid credentials, unknown login names, expired or revoked tokens and disabled accounts return 401 `unauthorized`. Unknown operations return 404 `not_found`. A taken name returns 409 `conflict`. Both login methods and registration share a process-wide limit of 120 attempts per 60-second window. Excess attempts return 429 `rate_limited`. Entropy or database failure can return 503 `unavailable`.

Migration 0002 stores account names, IDs, creation times and disabled status. PostgreSQL holds only SHA-256 hashes of the credentials. Expired session hashes and metadata can remain until the next login, revocation, rotation or account removal. Account names and the current secret hash persist until account deletion or database removal, with the hash replaced on rotation. Backups can retain earlier data. Keep database access and backups private. Restoring an older database can restore prior credentials and revocations may be lost.

## Sign back in during play

An expired session, a revoked device and a disabled account all return 401 `unauthorized`. The game cannot tell them apart from this response. The five [SDK examples](clients.md) use the same sequence.

1. On 401 stop writes and [notification waits](notifications.md). Close player sockets and discard that client's view. Ignore late replies from the old session, even if the same account returns. After `auth.logout` stay signed out.
2. Wait for the player to choose sign-in. Only then obtain the secret from the game's credential store or request a fresh external proof. Create a new player client with the returned token. If sign-in fails, stay signed out.
3. Compare the returned ID and `auth.me` with the previous account ID. For the same player, read the profile version, wallet, inbox and active match again. Recheck the [lobby seat](lobby.md) or [Arena state](arena.md) before reconnecting. A fresh login does not extend game deadlines.
4. A previously authorized write may have committed. Check the saved version or [receipt](data.md) before deciding what to do. Never automatically repeat a save or winning move. For a different player start with a fresh view, without the previous account's cursor or pending commands.

To try TypeScript, use Node 26 and the [PostgreSQL 16 tools](../CONTRIBUTING.md). From the checkout root run

```sh
cargo build --locked
python3 -B tools/player_session.py ts
```

Expect `ts session=ok`. Replace `ts` with `go`, `rust`, `lua` or `godot`, or omit it to run all five. Use `--engine PATH` for Godot outside PATH. The [runner](../tools/player_session.py) creates and removes a temporary database. It supplies synthetic credentials through a private pipe and moves the session deadline during a save and a notification wait. It checks one saved version, one award and an empty inbox for the second player.

## Recoverable rotation

Use [migration 0017](../migrations/0017_accounts.sql) and the two-step flow for new clients.

1. Call `auth.rotate_begin` with the current session and secret. The old login still works. A lost response leaves it usable. Only one proposal per account is allowed. Another begin or a legacy rotation returns 409 `conflict` while a proposal is live.
2. Save both secrets and the initiating session securely before confirmation. A proposal expires in five minutes or when that session expires or is revoked, whichever comes first. Logging out of that session cancels the proposal. A pending secret cannot log in.
3. Call `auth.rotate_confirm` with the proposed secret and initiating bearer. A successful commit retires all old sessions, including those from linked providers. A wrong proposal, wrong session, expired proposal or replay returns 401 and changes nothing.
4. If the outcome is unknown, resume the same confirmation. After 401 try local login with the proposed secret. If that also returns 401, try the previous secret. Keep both until a login succeeds or the confirmation returns a session. A lost confirmation response can leave one additional session. Inspect `auth.sessions` and revoke any unused sessions.

The [TypeScript helper](../sdk/rotation.ts) takes a storage callback supplied by the game.
Serialize changes per account. Store each complete record atomically in a private credential store and resolve the callback only after a durable write. Load the last saved record after any interruption. Resume only when it contains `next`. The helper stops on a storage or transport error and leaves recovery to the next invocation.

```ts
import { rotateSecret, resumeRotation } from "./sdk/rotation.ts";
import type { Credentials, PendingRotation, SaveCredentials } from "./sdk/rotation.ts";

async function change(port: number, saved: Credentials | PendingRotation, save: SaveCredentials) {
  const result = "next" in saved
    ? await resumeRotation(port, saved, save)
    : await rotateSecret(port, saved, save);
  // If changed is false, the original login worked and the proposal is inactive.
  return result;
}
```

Pending rows hold a digest, account ID, session ID and deadline. Session deletion or the next rotation after expiry removes the row. Pending changes are excluded from project backups. A database crash can discard them without changing the established secret. The legacy call keeps its original wire format and still risks loss of access on a missed response.

## Linked identities

[Migration 0012](../migrations/0012_identity.sql) adds optional sign-in methods
for existing accounts. The local name and secret remain mandatory. The server
never matches names or email addresses to an account or merges player records.
Each verified provider and subject pair belongs to at most one account.

| Operation | Input and effect |
| --- | --- |
| `auth.link` | Send your bearer token plus `secret`, `provider` and `proof`. A fresh proof for this account and the current local secret are both required. Returns a new link `id` and `provider`. |
| `auth.identities` | Send `{}` with the token to list your external `links` in ascending ID order. Each contains only `id` and `provider`. |
| `auth.login_external` | Send `provider` and a new login `proof` anonymously. Returns the original account's `id`, `name` and a fresh `token`. The profile and wallet stay with that account. The usual expiry and eight-session limit apply. |
| `auth.unlink` | Send your bearer token plus the link `id` and current `secret`. Returns `unlinked: true` and revokes all sessions issued through that link, possibly including the caller. A missing or foreign link returns `unlinked: false`. |

Only external methods have link IDs. Even after the final unlink, local login
still works. Rotation revokes all sessions and leaves the links intact.
A disabled account cannot use linked login. A duplicate link, a competing
claim or a ninth external link returns 409 `conflict`. If a link response
is lost, inspect `auth.identities` before attempting another change.
Login with an unknown provider, invalid proof or missing link returns
401 `unauthorized`. Failure of the test provider store returns 503
`unavailable`. Local login needs no provider proof.

### Studio backend on loopback

The `studio` provider trusts a separate local backend operated by the game owner.
That backend authenticates the player itself and derives a stable, opaque subject
from its own records. Never accept a player-supplied subject. Use a case-sensitive
identifier of 1–128 ASCII letters, digits or `_-.:`. Prefer random IDs over
personal information.

As owner, call `admin.grant` with `{"role":"identity"}` in this project. Give
only the returned token to the sign-in service. It sends this bearer with
`admin.identity_proof`. Keep the token off player devices. Anyone with it can
issue sign-in proofs for linked subjects. [Rotate it separately](console.md#roles-and-tokens)
from the dispatcher. Existing proofs keep their original deadline after revocation.
Owner calls still work. Other roles receive 403. The server requires owner
configuration. No external service is contacted.

| Backend call to `admin.identity_proof` | Purpose |
| --- | --- |
| `{purpose: "link", subject, target_id: accountId}` | Authorize linking this verified subject to one enabled player account. Confirm the intended account with the user. |
| `{purpose: "login", subject, target_id: null}` | Authorize login through the current link. The server resolves the account. The field `target_id` is required. |

On success, the backend forwards only `provider`, `proof` and the Unix-second
deadline `expires_at` to that authenticated player. The client sends only
`provider` and `proof` to `auth.login_external`. For `auth.link` it also
supplies its own local secret and bearer. Never send those credentials to
the studio for proof issuance. The proof RPC returns 400 for an invalid
purpose or field, 404 for an unknown or disabled target or a missing login
link and 409 at 32 outstanding proofs for one account.

A 32-byte random proof works once for at most one minute. Only successful
transactions consume it. Unlinking deletes outstanding login proofs for that
link and revokes sessions it created. Reassigning the subject gives the new
owner a different link. The unlogged proof table stores only subject and proof
digests, account ID, optional link ID and issue and expiry times. Issuance
prunes expired proofs for that account. The table's contents are excluded
from project backups. Durable links survive restarts.

### Check sign-in with local Keycloak

The [OpenID Connect example](../examples/oidc/README.md) uses the studio proof flow above. The backend requests only `openid`, checks state, nonce, PKCE and the signed ID token, then maps the verified issuer and subject to a stable identifier. It keeps the provider credentials and `identity` token off player devices. Use a separate attempt per browser session. Discard it after a callback, cancellation or five minutes.

Start with [Docker, PostgreSQL 16, Node.js 26 and Playwright](../CONTRIBUTING.md#exercise-keycloak-sign-in). From the checkout, with the browser environment configured, run

```sh
cargo build --locked
python3 -B tools/oidc.py
```

This runs Keycloak 26.8.4 locally with two temporary users sharing the same name and email. Setup downloads locked packages from npm and may pull the official container image. The check exercises a provider refusal, consent cancellation, explicit linking, sign-in and replay. The second user cannot open the first user's profile. After stopping Keycloak, the check signs in locally, reads the same saved profile and waits 61 seconds for a proof to expire. Expect `Keycloak stopped, local login, saved profile and expired proof rejection OK`. The temporary realm, browser contexts and game database are discarded. The Docker image can remain cached.

If the provider is unavailable, offer local sign-in. For a missing link, sign in locally and request linking to the intended account. Never reuse a callback or an expired proof. The local check requires no public identity account and covers only this provider configuration.

### Local test provider

For `test`, only a trusted fixture on a disposable database chooses a
random 32-byte synthetic subject and a separate random proof for each action.
It writes the subject digest, SHA-256 digest of the proof string and intended
target into `keldryon.test_identity_proofs`. A link proof targets a specific
account. A login proof has a null target and must be issued after the link was
created. Keep the opaque proof private and transmit it only in the JSON body.
The server looks up the subject in that store and accepts no subject field
from the player.

A proof expires after at most one minute. A successful transaction consumes
it. A failed transaction rolls back consumption. After an interrupted external
login, request a fresh proof and check the session list. The test store is
unlogged and excluded from project backups. Expired and unused rows may
remain until the fixture or database is removed. Durable links retain the
provider name, subject digest, link ID, account ID and creation time until
unlink or account deletion. Restoring a backup can bring back earlier links.
Stop writes, preserve the current database and restore the matching prior
backup and binary for rollback.

After building, run `python3 -B tools/alpha.py auth` for the
[account checks](../tools/scenarios/auth.py), including both providers and concurrent changes.
Run `python3 -B tools/alpha.py sdk` for the [SDK recovery example](../sdk/rotation.mjs).
It drops successful responses locally after a real RPC and uses an in-memory store to simulate interrupted writes.

## Sign-in limits

When `KELDRYON_RATE_LIMITS=1`, registration and sign-in share a source budget. Honor `Retry-After` on HTTP 429. Signing in again keeps the same account budget. See [request limits](api.md#request-limits).
