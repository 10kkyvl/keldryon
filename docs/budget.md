# Monthly capacity and spending limits

Use the [console](console.md) or a separate [administrator client](sdk.md) to set a ceiling for **one isolated game database**. This is a local model. Amounts are illustrative integer US cents. It does not charge a card, start a VM, meter actual bytes, provision a standby or control a provider invoice. The database does enforce the configured cap on reservations and the resulting number of concurrent matches. There is no charge per player, guest, API call or match.

## Set a ceiling and book capacity

1. Read `admin.budget` with `{}`. The period comes from PostgreSQL in UTC, formatted `YYYY-MM`. A fresh database starts at revision 0 in self-hosted mode with no spending and no match quota.
2. Send `admin.limit` with the latest revision, for example `{"enabled":true,"revision":0,"cap_cents":1000}` for a ten-dollar ceiling. Save the returned revision. **Enabling limits without any reservations blocks new matches.** Existing matches can continue.
3. Pass the allocation below to `admin.quote`. Read the line items, slots and total. A quote does not change any records.
4. Submit `admin.reserve` with the allocation, quoted amount, policy revision, current period and a fresh opaque ID. Save that exact request before sending. A lost response can be recovered by resending the same request. Use a new ID only for an intentional new reservation.
5. Check `admin.budget` and `admin.statement`. For a consistent backup, stop writes and follow [the recovery procedure](operations.md). The archive includes the policy and event history.

Example allocation for one shared unit with 10 GiB of storage, 5 GiB of egress and 5 GiB of backup space

```json
{"plan":"shared","units":1,"storage_gib":10,"egress_gib":5,"backup_gib":5,"ha":false}
```

The quote is 550 + 80 + 10 + 15 = 655 cents. With a ceiling of 1,000 cents, this reserves one match slot and leaves 345 cents. A repeat under the same ID returns the first receipt. Another identical block under a fresh ID is refused with `409 budget_exceeded`. The [live SDK check](../sdk/smoke.mjs) also exercises the exact-cap case. The request uses the current returned period and revision.

```ts
const allocation = {plan:"shared", units:1, storage_gib:10, egress_gib:5, backup_gib:5, ha:false};
const policy = await admin.call("admin.budget", {});
const quote = await admin.call("admin.quote", allocation);
const request = {
  revision: policy.revision, period: policy.period,
  request_id: crypto.randomUUID(), allocation, expected_cents: quote.total_cents,
};
const receipt = await admin.call("admin.reserve", request);
```

## Illustrative rate card

| One unit | CPU | Memory | Database | Slots | Base cents |
| --- | --- | --- | ---: | ---: | ---: |
| shared | 250 milli-vCPU at 300 cents | 512 MiB at 150 cents | 100 | 1 | 550 |
| dedicated | 2,000 milli-vCPU at 6,000 cents | 8,192 MiB at 2,400 cents | 600 | 4 | 9,000 |

- Choose 1–100 whole units. `ha: true` adds one duplicate of the combined CPU, memory and database cost. Standby resources add no active slots.
- Storage costs 8, outbound traffic 2 and backups 3 cents per GiB. Specify 0–100,000 whole GiB of each for the entire reservation. These amounts are added once. The three resources have independent allowances.
- Prices cover the rest of the current UTC calendar month, without prorating or automatic renewal. The cap is 0–100,000,000 cents. Slots represent a configured admission rule. The [load test](multiload.md) does not establish how many players a particular VM can host.

## Enforcement and recovery

The optional policy applies at the creation of a match from the queue or from a private lobby. Ready checks and games in progress each occupy one slot until finished, declined or expired. Independent servers using the same PostgreSQL database check the same policy and count. While full, a new pairing or lobby start returns `429 capacity_full` and the transaction rolls back. A waiting ticket can still be created when it has no opponent. Client code should check `match.current` before rejoining. The guest relay, authentication, chat and storage are independent of this match limit.

The highest crossed spending threshold is 70, 90 or 100 percent. Zero means no warning. With a zero ceiling and enforcement enabled the threshold is 100. Thresholds are visible in snapshots. There is no outbound notification. At the month boundary spending and slots reset to zero. The cap and enabled flag persist. Active games can finish and count against any new slots. Operators must deliberately reserve again. Turning enforcement off restores self-hosted admission. It does not erase history, reset spending or authorize additional reservations.

The [RPC schema](../api/budget.json) specifies exact fields. Use a [console credential](console.md#roles-and-tokens) for every operation. Support, operator and owner tokens can read the current budget and get quotes. Only the owner can change the limit, reserve slots or read the statement. The game lock serializes policy changes, reservations and match creation. A changed limit advances the revision, and repeating the same limit with the current revision is a no-op. Reservations leave the policy revision unchanged. They only add spending. A cap below current spending, an old revision, a changed price, a different period or reserving while disabled gives `409 conflict`. Request IDs are unique for the lifetime of a database, 1–64 ASCII letters, digits, hyphens or underscores. Reusing an ID for different inputs is a conflict. A matching replay returns the original receipt even after policy changes.

`admin.statement` gives up to 50 events ordered by ascending ID. Pass `next` as `after` until it is null. Each row holds the post-change ceiling, monthly reserved amount, slots and a Unix timestamp in seconds. Reservation details include the allocation and original quote. Keep IDs free of personal data. Export is for reconciliation. Only the complete PostgreSQL backup can recover the game. A stale snapshot can lose later reservations and replay keys. Reconcile it with the last exported statement before enabling writes. Keep a single writable database per game.

Run `python3 tools/alpha.py budget` after building. The scenario uses disposable data. It simulates a period change by aging test rows. The simulated calendar and illustrative rates make no claim about live billing.
