# Notification delivery

For account notifications, use [notification.wait](../api/stream.json) with an authenticated player and `{"after":0}` for the first page. Each response contains up to 64 retained events in ascending ID order. The returned `cursor` tracks delivery independently of the account-wide read flag. New pages start strictly after the previous cursor. IDs may have gaps between recipients.

A request waits up to two seconds for a change. It releases the PostgreSQL connection while waiting, subscribes before the initial read and checks the session again on wake-up. A write on another process becomes visible by the final read. Empty pages are normal. The process allows 32 simultaneous waits. Back off on 429. End the subscription on 401 and discard the old session's view. Guest tickets cannot authorize this operation.

If the cursor is absent from retained history, including after group disband, `reset` is true and the events array is empty. Replace the view with `notification.list` and resume from the latest ID in that snapshot, or zero for an empty inbox. Refresh outstanding [social invitations](social.md) from their source of truth. Lobby and temporary party invitations have separate lists.

## TypeScript

The [Inbox helper](../sdk/inbox.ts) wraps one player client. It rejects overlapping reads and performs the snapshot recovery on reset. Persist a cursor together with the rendered events for that account, use the event ID as the unique key and acknowledge after applying each event. A delivery retry can return the same ID. A repeated acknowledgment has no additional effect.

```ts
import { Inbox } from "./sdk/inbox.ts";

const inbox = new Inbox(player, savedCursor);
const page = await inbox.next();
if (page.reset) messages.clear();
for (const event of page.events) messages.set(event.id, event);
await saveView(messages, inbox.cursor);
for (const event of page.events) {
  if (event.unread) await inbox.acknowledge(event.id);
}
```

Retry pending acknowledgments from stored IDs after a disconnect. Call `inbox.close()` before switching accounts. It suppresses late delivery and leaves an outstanding HTTP request to finish within its deadline. Start a new helper with the new account's own cursor. See the [live SDK test](../sdk/inbox.mjs) and [two-session and retention tests](../tools/scenarios/stream.py).
