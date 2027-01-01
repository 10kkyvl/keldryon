# Data handling in the local Alpha

## Documentation website

The static site on GitHub Pages uses browser local storage to remember your theme (`keldryon.theme`), documentation language (`keldryon.lang`) and programming language (`keldryon.example`). Change a selection or clear site data to reset it. Syntax highlighting is built into the static pages. The website only displays and copies sample code. Run the examples locally with disposable data. Search uses a downloaded index and processes queries in the browser. The room animation replays a local example. It sends no game messages. The site includes no analytics. GitHub serves page and asset requests under [its privacy statement](https://docs.github.com/en/site-policy/privacy-policies/github-general-privacy-statement).

## SDK examples

SDK traffic goes to the configured loopback port. Keep credentials in memory or a private store. A pending rotation contains both secrets. Replace it atomically after confirmation. The example launchers use disposable accounts, local PostgreSQL clusters and synthetic data. Running a program directly against your own database leaves those accounts and saves there.

## Optional Keycloak example

The [sign-in example](docs/auth.md) uses a separate studio backend. The browser visits the configured provider, which handles credentials and its own session cookies. The backend requests only the `openid` scope, receives the authorization code and tokens, and derives a subject from the verified issuer and subject identifier. Keldryon receives that pseudonymous value and the link target when linking. It stores a digest. It receives no provider password, email or ID token. Treat the derived value as personal data.

Keep the callback URL, tokens, authorization codes and proofs out of logs and browser history wherever possible. Dispose of pending attempts on cancellation or expiry. Removing a link in the game leaves the account and session at the provider in place. The local test imports a temporary Keycloak realm with synthetic accounts and random secrets. It uses local login forms and a loopback callback, and removes the container on exit. Setup downloads JavaScript packages from npm and may fetch the Keycloak image from quay.io. These registries receive download requests, never the test accounts. If you run your own provider, check its retention and session policies separately.

## Guest rooms

The host's network stack sees loopback endpoints, timing and bytes. By default the process uses no per-address accounting. HTTP headers, including the bearer ticket, and WebSocket frames are parsed in memory. The service stores unspent random tickets for up to 30 seconds plus the next cleanup pass (normally one second). Redemption consumes the ticket. The live session keeps a numeric ID, optional room membership and a bounded outbound queue. A room code lasts until the final participant leaves. Messages and control frames can remain temporarily in buffers and queues. The v1 relay keeps no history. Opting into v2 keeps a rotating one-use resume credential and a per-room suffix of up to eight events and 12 KiB of serialized messages in process memory. Messages can remain until displaced or the room closes. An interrupted seat holds its identity for up to 15 seconds within the original session. Explicit leave and queue eviction revoke it. The last exit or reservation expiry removes the room history. Keep Authorization and resume headers out of logs.

Leaving clears membership. A session keeps a monotonic expiry deadline in memory. It ends at most 15 minutes after ticket redemption, even if the guest keeps sending messages. A disconnect, 60 seconds of inactivity or overload can end it earlier. On expiry the server removes membership before attempting to close the transport. Bytes already sent can still arrive. Restart clears process state. This is logical removal with no secure memory erasure guarantee. Other clients can retain received data. There is no export or deletion service for transient room data.

When admission limits are enabled, the listener derives an in-memory key from the direct IP or one IP asserted by the configured proxy. Only the keyed hash and aggregate counts remain in a bounded map. Entries expire after the ten-second window and the last live connection, plus a cleanup pass. Each process has its own random hash state. No address or header is sent to the database.

## Optional PostgreSQL storage

Using the account API retains game state across server restarts. The database and backups contain sensitive data. Use invented names and synthetic payloads. Anyone with database access can inspect these records.

| Data and purpose | Access and lifetime |
| --- | --- |
| Account ID, name, status, timestamps and hash of a server-generated secret | Name lookup by signed-in players. Name and ID can appear with standings. Retained until account or database removal. Rotation replaces the current hash |
| Access token hashes, session IDs and times | A player and the operator can inspect live session metadata. Sessions last one hour. Expired rows can remain until another login, revocation, rotation or removal |
| Pending secret rotation | Account, initiating session ID, proposal digest and expiry. Five-minute validity. Rows clear on replacement, confirmation or session deletion |
| Studio proofs | Subject and proof digests, target, optional current link and timestamps. Single use within 60 seconds. Issuance can remove expired rows for the account. The game server makes no provider requests |
| Optional request windows | Project totals and account IDs with counts and expiry. Unlogged records expire after 60 seconds and are deleted in batches while a server is running. Cleanup may lag during downtime. Excluded from the backup tool |
| Match checkpoints | A counter game's player IDs, rule revision, version, state and deadline remain with the match. Up to three subsequent commands include actor, version, take and database time. A fourth move or a win replaces the snapshot and clears the tail. Both tables are backed up |
| Worker registry | Owner-only logical names, region, slots, generation, random process ID, expiry and drain timer. Up to 128 names remain until replacement or database maintenance |
| Arena handoff | Unlogged assignment with logical server, match ID, server token digest, issue/start times and two short-lived seat tickets. Players can retrieve only their own ticket. Ticket values clear on settlement or in a bounded sweep after ten seconds. The remaining row expires after an hour. Cleanup can lag when the database or service is unavailable |
| Arena outcome | Revision, assignment marker, winner, ticks and elapsed rule time remain with the match. The worker keeps the input mask history only in memory and sends the final history to the two seats |
| Identity links and test proofs | Links retain the provider, subject digest, account and creation time until unlinked. One-minute proof rows hold digests, timestamps and an optional intended account. Used proofs are consumed. Unused rows may remain until fixture cleanup |
| Atomic save receipts | Owner, request ID, payload digest and assigned versions retained for replay until account or database removal. Deleting the corresponding object leaves its receipt in place |
| Delegated staff tokens | Owner sees grant ID, role and creation time. Only the digest is stored with this metadata. The record lasts until revocation or database removal |
| Blocks and mutes | Pair preferences last until removed. Hidden-message references expire with the message |
| Reports | An operator or owner can read reported text, sender, message ID and time. The case stores the message ID, time and decision. Removed messages have their text replaced. Cases expire on eviction or disband |
| Temporary parties | Current members see the roster, leader, order and confirmations. They survive reconnects until departure or removal. Invitees can read invitations for five minutes. Expired rows may remain until later activity |
| Item grants and rules | Participants can read the selected rule. Only the recipient can read their grant history, item, quantity, result ID and time. Retained with the game data |
| Profile, named JSON objects, visibility and versions | Private to the owner except for objects explicitly readable by all signed-in players. Retained until replacement, deletion or database removal |
| Friend requests, relationships, groups and invitations | Membership and relationships control access. Persist until removed, declined, disbanded or the database is removed |
| Group messages, sender ID and time | Current members can read from their last admission. Last 50 per group, deleted on eviction or disband. Leaving does not erase past messages |
| Notifications, related IDs and read state | Last 64 per recipient, no message text. Acknowledgment retains the row. Group disband removes related notifications |
| Lobby membership, order, invites, heartbeat times | Participants and addressed invitees see permitted records. Presence lasts 30 seconds and seats are reserved until 90 seconds after a heartbeat. Expired state clears on successful lobby activity |
| Queue, selected region, timing, win count and tolerance | Used for matching, removed on pairing, cancellation or cleanup after expiry |
| Participants, deadlines, readiness, last move and result | Available to the pair. Match snapshots have no automatic deletion |
| Award ID, match and account IDs, amounts and timestamp | Private ledger. Player names, IDs, points and rank are visible to signed-in players. The fixed reward rate also allows balances to be inferred. No automatic deletion |
| Administrative changes, target ID, time and revoked count | Role-based staff access. Last 50 visible through the API. Stored without a time limit |
| Match ID, short-lived process ID, epoch and lease expiry | Participants see routing state for their match. Successful release clears the process ID and expiry. Expired IDs may remain internally until takeover or removal. Epochs stay with the source database |
| Capacity policy, accepted quotes, reservation IDs, counts, UTC period and timestamps | Operator-only events retained for audit and replay protection. Unaccepted quotes create no events. Keep personal information out of request IDs |

The [backup](docs/operations.md) excludes the worker registry, active dispatches, pending rotations and proofs. The arena process receives both seat tickets through a private pipe. Its private output includes a listening port, match identifier, result or stop reason and timing. Keep this stream out of service logs.

The console keeps its bearer key in page memory until sign-out or reload. The server compares its digest independently of player sessions. Operator actions do not record the key or player secrets. Disable administration by removing the key and restarting. A budget export downloads up to 50 events from the current page as JSON. Files remain on the operator device until deleted, including after sign-out. Service logs and browser memory are outside database backups.

Profile and object owners can delete individual records. There is no general self-service account erasure or retention job. Removing a test environment must include any database volumes and backup copies you intend to discard. The project backup utility excludes session, lease, staff, temporary party and provider proof rows. It retains account secret hashes, identity links, save receipts, moderation records, grants and budget events. Operators control file access and deletion. A restore can reintroduce older data or credentials. Revoke affected credentials before reuse.

## Offline release control

The installation retains signed binaries, manifests, signatures, the pinned public key and local receipts with time, version, action and previous slot. Each slot directory is owner-only. The operator retains or deletes these files separately from the game database. Keep signing private keys off the managed node.

Enrollment writes a local handoff file `access.token` with mode 0400. Protect it and remove it after secure handoff. The mode 0600 control database holds a digest until revocation. Audit rows retain time, result, recognized operation and version, and a digest of the request ID. Invalid or unauthenticated inputs only record time and outcome. The local audit and consumed IDs persist until the workspace is retired. Revocation removes the handoff file if still present and invalidates existing token copies. The controller and the application exchange no player data.

## Tests and logs

The Alpha checks exercise synthetic traffic in a separate temporary cluster, including test-only administrative actions and credential expiry. The v1 fixtures use synthetic examples. The separate migration check starts a temporary local PostgreSQL cluster with a private Unix socket, tests schema metadata and removes the cluster after the run. It does not receive game traffic or player data.

Server output contains startup and shutdown events, the selected port and predefined failures. Demo output adds synthetic results and timings. No routine payload, credential, room code, address or guest ID logging. No bundled analytics or crash uploader. Database and backup destinations are operator-controlled. Dependency downloads during setup are separate. Host crash dumps, swap, terminal history, external proxies and log collectors may retain sensitive data. Operators control retention, dump policy and access. Keep proxies off, redact headers and query strings and avoid recording traffic. See [configuration](README.md).

Managed services are outside this prototype. They need separate purposes, roles, retention and deletion policies before launch. Optional analytics would require explicit enablement.

## Private rooms, Arena and diagnostics

Lobby sockets keep a session digest, account and seat identifiers and bounded pending messages in process memory. Lobby peers see the authenticated sender ID. No room history is written to PostgreSQL. A hosted race stores a bounded input journal, session numbers, seat generations and the match outcome with the match, including in backups. These numbers cannot authorize a connection. The dispatcher keeps its random launch credential privately. Pending assignments store only its digest and the temporary seat tickets, excluded from backups.

When enabled, owner metrics expose aggregate counts and timings. They have a fixed set of fields and contain no addresses, player IDs, tokens, message text or room names. Process counters last until shutdown. Shared queue and epoch counts are computed from existing records at read time. Nothing is sent to an external collector.

## Studio gateway and team data

The optional [gateway](docs/gateway.md) terminates TLS and processes the client IP, headers, tickets and request body. The supplied template disables request and error logs. Operators control any upstream logging, certificate storage and retention. The SDK takes its trusted address book from the game. The team queue is transient and excluded from backups. Team seats, rule identifiers, state and outcomes are persistent. Treat every board as visible to all participants. Keep secrets out of game commands and state. Only run reviewed, trusted rules on the service account.

## Seasons, tournaments and viewing grants

Match completion times, final monthly ranks, account IDs, tournament registration, pairings and results survive restarts and backups. No automatic retention deadline is set for them. The spectator view exposes only match state, remaining count and version. A grant associates a match and viewer with one session on first use. It expires after five minutes and can be revoked earlier. The unlogged grant table is excluded from backups. Session deletion removes bound grants. New invitations also clean up expired rows in small batches.

## Operator evidence and player copies

From migration 25, selected authenticated management operations record the operation ID, role, action, time, outcome and, where applicable, the affected role. Attempts and outcomes commit together. The history excludes invalid credentials and transactions that could not commit. It does not reconstruct earlier events. Operators with access can download a page. A downloaded file survives sign-out and role revocation. Store it privately and remove it when the investigation is complete. Database backups include this history.

A backup verification uses a separate temporary cluster. Store the verified archive outside the checkout with owner-only access. The report records a digest, schema version, check time, restore duration and age of the latest award entry. The owner controls retention. The first-game timings and candidate reports stay with the person running the tools unless explicitly uploaded as CI artifacts.

The [player data tool](docs/data.md) reads one local project. The preview returns counts and categories. Exported JSON Lines include private account records and the player's own content. Inspect free-form text and game-defined JSON for personal information before sharing. Keep the archive private, transfer its digest separately and remove the file when finished. Cleanup runs only in the synthetic clone drill. Shared records, group ownership and the retention of earlier backups need an owner decision.
