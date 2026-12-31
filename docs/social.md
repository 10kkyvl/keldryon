# Friends, private groups and notifications

The persistent API requires PostgreSQL with the current migrations, including [groups](../migrations/0007_social.sql) and [moderation](../migrations/0011_roles.sql), and an authenticated account. Send an HTTP POST to `/v1/rpc/<operation>` with `Content-Type: application/json`, `Authorization: Bearer <access>` and a JSON object. Use `{}` for calls without arguments. The [contract](../api/social.json) lists every input and response. IDs are integers from 1 through 9007199254740991. Sender and recipient permissions come from the authenticated account.

## Friends

If the recipient is disabled before a waiting friend request can proceed, the server returns 404 without creating a relationship or sending a notification.

1. Use `friend.find` with `{"name":"pilot"}` for exact, case-sensitive lookup. The response contains only the enabled account's ID and name. There is no wildcard or prefix search.
2. Send `friend.request` with `{"player_id":42}`. The other account sees an incoming request in `friend.list`. Both players see their own relationships sorted by player ID with state `outgoing`, `incoming` or `friend`. Each account can have up to 64 friends and pending requests combined.
3. The recipient uses `friend.accept` or `friend.decline` with the sender's `player_id`. The sender can cancel a pending request with `friend.remove`. Either friend can remove the friendship. Removing a friendship leaves existing group invitations and membership intact.

A repeated outgoing request returns `{"changed":false}`. Sending a request in the opposite direction or to an existing friend returns 409. Accepting, declining or removing an inapplicable relationship returns `{"changed":false}`.

## Groups

A group is a persistent membership and chat history. A [temporary party](party.md) and a [lobby](lobby.md) each have their own seats and invitations.

- `group.create` takes a nonblank name of at most 64 UTF-8 bytes without control characters. Names may repeat. The creator becomes the owner and first member. Save the returned `group_id`.
- The owner calls `group.invite` with `group_id` and the `player_id` of an enabled friend. Each account may belong to 16 groups and each group may have 16 members including the owner. Pending invitations count toward both limits.
- `group.list` shows the caller's memberships and invitations sorted by group ID, including the group name, owner ID and `invited` flag. Invitees call `group.accept` or `group.decline` with the group ID. Only members may call `group.members`. It lists members by player ID and includes pending invitees only for the owner.
- Members can call `group.leave`. Only the owner can call `group.kick` to remove another member or revoke a pending invitation. The owner must use `group.disband` to close the group. This deletes all its membership records, chat messages and associated notifications.

Mutations returning `changed` report whether the requested transition occurred. A block takes priority over invitation retries. Otherwise, if the owner repeats `group.invite` for an enabled invitee or member, it returns `{"changed":false}` without another notification, even after the friendship ends. The invitee can still accept. Repeating `group.accept` as a member also returns `{"changed":false}`. Once the invitation or membership ends, a new invitation requires friendship again. Inviting a disabled account returns 403.

Missing group access, including after a successful exit or disband, returns 403. Creating a group always allocates a new ID.

## Private group chat

Use `chat.send` with `{"group_id":7,"text":"Ready?"}` and poll `chat.list` with `{"group_id":7,"after":0}`. Each successful send creates one message, even on retry. Text must contain a non-whitespace character, have no control characters and fit in 1024 UTF-8 bytes. Render names and messages as untrusted plain text.

Each read and send requires current membership. Messages are ordered by increasing ID. The optional `after` cursor excludes that ID and earlier messages. It defaults to zero. `sent_at` is Unix time in whole seconds. Only the latest 50 messages in the group survive, and callers can see only messages sent since their latest admission. A gap may mean messages were evicted or IDs were allocated elsewhere.

Leaving or being removed immediately blocks subsequent reads and sends. Previous messages from the departing player remain visible to eligible members until eviction or disband. A racing send can commit before removal. Clients may retain responses they already received. These operations share a PostgreSQL transaction lock across social requests to order membership checks, quotas and messages. High traffic may cause timeouts. There is no dedicated spam throttle. Only group members receive chat history. A reported message is also available to authorized reviewers as described below.

## Muting and blocking

Use `{"player_id":42}` with these operations. They affect the caller's account across all sessions. Retries return `{"changed":false}` when the setting is already in effect.

- `chat.mute` hides this sender's existing and future group messages from the caller. It leaves invitations and notifications enabled. Use `chat.unmute` to stop muting.
- `friend.block` also hides the sender's messages from the caller. It cancels pending friend requests and group, lobby and party invitations between the pair in **both** directions. Neither player can invite the other or accept a pending request while blocked. Repeating an invitation cannot bypass a block. No new inbox items pass between them, including a kick notification. Existing notifications remain history. The server never sends a notification announcing a block.
- `friend.unblock` clears the caller's block. The other party's own block and either player's explicit mute remain in effect. Resuming interaction requires fresh requests. Messages hidden before or during a restriction remain hidden after it ends, even with `after: 0`.
- `friend.blocks` takes `{}` and lists only the caller's preferences by player ID. The `muted` and `blocked` flags represent separate settings. Each account can have up to 256 distinct targets with either setting active.

Blocking preserves accepted friendships, group membership, rosters and seats. It does not exclude a player from matchmaking. A blocked member can still send to the group and can see the caller's messages unless they set their own restriction. The group owner retains the right to kick. A concurrent send can commit before a block takes effect. Subsequent reads by the blocker exclude it. Other members still see it, subject to their own settings. Clients should clear locally cached messages from the muted or blocked sender.

## Reporting a message

Before muting or blocking, use `chat.report` with `{"group_id":7,"message_id":23}`. The caller must be a current member and able to read that exact message from another player. Wrong group, self-authored, hidden, removed, pre-admission and evicted messages all return 403. The server returns `{"received":true}` for a valid report, including repeats by the same member or another reader. It opens at most one case per retained message and never reveals its status to players.

Only the [operator and owner](console.md#review-reports) can read pending cases. They receive the reported text, message ID, sender ID and report time. The case stores a reference, time and decision, without a copy of the text or reporter identity. Dismissal leaves the message visible and closes the case. Removal replaces the stored text and excludes the message from future reads by everyone. The row continues to count toward the 50-message limit. Eviction or group disband deletes the case, even if review is pending. A client or earlier backup may retain a copy.

## Notifications

`notification.list` returns the caller's 64 newest notifications in descending ID order and their total unread count within that retained set. Events cover `friend.request`, `friend.accept`, `group.invite`, `group.accept` and `group.kick`. Only a successful change generates an event for the other party. Group acceptance notifies the owner. A notification stores IDs, kind and unread state. The group ID is null for friendship events. There is no chat text in the inbox.

Use `notification.ack` with `{"id":12}` to mark one item read. A repeated, missing or foreign ID returns `{"changed":false}`. Acknowledgment leaves the record in place. Unread events can be evicted too. Check the relationship or group list for current state before acting on older notifications.

For incoming events without repeated polling see [notification delivery](notifications.md). Social data persists across restarts with no time-based expiry. Operators should account for database backups and access controls. The separate [guest relay](protocol.md) does not share this history or membership.

## Error responses

Errors are JSON objects such as `{"error":"forbidden"}`.

| HTTP and code | Reason |
| --- | --- |
| 400 `invalid_input` | Wrong shape, unknown field, invalid ID or cursor, self-directed friendship or preference, invalid text or name. Lookup names use the same text rules with a 32-byte limit. |
| 401 `unauthorized` | Missing or invalid account session |
| 403 `forbidden` | Blocked interactions, ineligible reports, missing group access, restricted owner action, self-invite or self-kick, ineligible invitation target |
| 404 `not_found` | Unknown operation or no enabled account for lookup or request, or unknown preference target |
| 409 `conflict` | Relationship conflict, account, preference or group capacity reached, or database conflict |
| 503 `database_disabled` or `unavailable` | Persistent API disabled, database failure or timeout |
