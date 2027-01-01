# Temporary parties

A party is a roster for a planned activity. It has its own leader and confirmation round. Players keep their friendships, chat memberships and lobby seats. The service does not enqueue a party or put members into a game automatically.

Use a player token with the [party operations](../api/party.json). A player can hold one seat across all parties. A party survives reconnects on the same database until the last player leaves. The backup utility omits these temporary rosters.

1. The leader calls `party.create` with `{"capacity":4}` for two to eight seats, including the leader. Save the returned `party_id`. If a reply is lost, use `party.get` to discover the existing seat.
2. Call `party.invite` with the party ID and a friend's `player_id`. A repeat returns `changed: false`. Invitations last five minutes. Each party and each invitee can have up to 16 pending invitations. An invitation reserves no seat. Blocking in either direction cancels that pending invitation and prevents another.
3. The recipient calls `party.invitations` with `{}`. Its timestamps are Unix seconds. Send the party ID to `party.accept` or `party.decline`. A repeated acceptance while seated returns `changed: false`. A missing or expired invitation gives 404. Competing claims for the final seat or by one player across parties give one success and a 409 conflict. Creating or joining a party clears other invitations.
4. Call `party.get` with `{}` for the current members in seat order, the leader, capacity and revision. Outside a party the members array is empty and the identifiers are null. Each member calls `party.confirm` with `{"party_id":1,"revision":2,"ready":true}` using the current identifiers. A repeated value returns `changed: false`. The group is ready when everyone has confirmed. Membership changes clear confirmations and invalidate the previous revision. Read again on 409.
5. Use `party.leave` with the party ID. The departing leader may include a member's numeric `successor_id`. Omit the field to pass leadership to the oldest remaining member. An explicit null gives 400. A non-member successor gives 409 and leaves the original roster intact. A non-leader cannot appoint a successor. Disabling an account removes its seat. A new leader invalidates outstanding invitations.

The [local test](../tools/scenarios/party.py) exercises competing admissions, stale revisions, leadership changes, a disabled leader and a separate chat group. Run `python3 tools/alpha.py party` after building with the [local prerequisites](../CONTRIBUTING.md).

When both players have confirmed the current revision, the leader can call `team.join` for a [2v2 match](team-game.md). Each member must still accept the proposed match.
