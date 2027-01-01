# Local developer console

The server embeds the console at `http://127.0.0.1:7350/console/`. Use the configured loopback address and actual port if different. The console needs a modern browser with JavaScript. No frontend build, CDN or additional service is required.

## Sign in

1. Configure a dedicated local PostgreSQL database via `KELDRYON_DATABASE_URL` and apply the migrations with `cargo run --locked -- migrate`.
2. Set `KELDRYON_ADMIN_TOKEN` in the server environment to a private random token of 32–128 ASCII letters, digits, underscores or hyphens. Start the server with `cargo run --locked`. Keep the listener private.
3. Open the console, enter that token and choose **Open console**. Player credentials and guest tickets cannot grant admin access.

**Server ready** reports the last successful `GET /readyz` check. A guest-only server can be ready with administration unavailable. HTTP 503 `database_disabled` means the database is unconfigured. HTTP 403 `admin_disabled` means the server lacks the admin token. Configure the missing setting and restart the server. For HTTP 401 `unauthorized`, check the token and sign in again.

## Roles and tokens

The existing process token grants the **owner** role after [migration 11](../migrations/0011_roles.sql). No extra setup is needed for a single owner. The console checks `admin.me` on sign-in and the server authorizes each RPC in its own transaction. A valid token with insufficient permissions receives HTTP 403 `forbidden`.

| Action | Support | Operator | Owner |
| --- | --- | --- | --- |
| View overview, players, session metadata and account audit | Yes | Yes | Yes |
| View current budget and estimate capacity | Yes | Yes | Yes |
| Read and export incident history | No | Yes | Yes |
| Revoke player sessions, review and decide chat reports | No | Yes | Yes |
| Enable or disable players | No | No | Yes |
| Change budget, reserve slots, inspect and export budget history | No | No | Yes |
| Issue, list and revoke staff tokens | No | No | Yes |

[Migration 25](../migrations/0025_incidents.sql) adds two service roles. They have no console access, including `admin.me`. Each row below lists the complete set of permitted calls for that credential.

| Credential | Calls |
| --- | --- |
| [Dispatcher](dispatch.md) · `dispatcher` | `admin.allocate`, `admin.assign`, `admin.assignment` |
| [Studio sign-in](auth.md) · `identity` | `admin.identity_proof` |
| Match server · separate per-match token | `server.started`, `server.result` for its match |

In **Staff**, choose a role, then **Issue token**. Save the token privately before closing the dialog. Only its digest, role, ID and issue time are stored in the database. Track the recipient of each ID privately. `admin.grant` takes one role such as `{"role":"identity"}`. Choose `support` or `operator` for a person, `dispatcher` or `identity` for a service. The server permits up to 64 active grants. If the response is lost, check **Staff** (`admin.staff`), revoke the unused ID and issue another. The owner role cannot be delegated.

**Revoke token** (`admin.revoke_staff` with the staff ID) invalidates that grant across processes using this database. A request that already acquired the grant can finish before revocation commits. The next request receives 401 and the console clears the displayed records. An idle page can still display previous results until its next request or sign-out. Revoke and issue a new token to change roles. Player credentials and access remain independent.

For planned rotation issue a replacement in the same project, switch that one service and revoke its old ID. The other service and existing match credentials or proofs keep their own lifetimes. Owner calls remain available. Test both roles and two isolated databases with `cargo build --locked` followed by `python3 -B tools/incidents.py` using [PostgreSQL 16](../CONTRIBUTING.md).

Staff and service tokens have no automatic expiry and survive restarts and owner key rotation. Removing the process token disables all admin RPCs on that process, including delegated access. Restoring the setting re-enables grants still present in the database. The project backup utility excludes staff grants. After restoring such a backup, issue new tokens as needed.

## Trace an incident

From **Incidents**, choose an action and local time range, then **Apply filters**. The table displays UTC. Select an operation ID to clear the other filters and see both the attempt and its outcome. A retry gets a new random ID. The result appears above the attempt. **Refresh** returns to the newest matching events.

The history starts with migration 25. It covers authenticated calls to change player access or revoke sessions, issue or revoke grants, drain or resume a node, set a limit or reserve capacity, assign or inspect a worker, cancel a launch and issue a studio proof. The role identifies the caller. A successful grant or revocation includes the target role. An `ok` means the call succeeded, including possible retries. An explicit `changed: false` or `created: false` gives `unchanged`. Check **Audit log**, **Budget events** or the current node state before concluding that a call changed anything.

The attempt and outcome are saved together. A rejected action records the error code after its changes roll back. Unauthenticated requests, malformed requests rejected before dispatch and transactions that cannot commit are outside this history. No player data, arguments, messages, credentials or proof contents appear in the export.

The [admin.incidents contract](../api/admin.json) takes optional `action` (full RPC name), `operation_id` (UUID), `from_ms` and `to_ms` (inclusive Unix milliseconds). Omit unused fields. Invalid values and explicit null return 400. Each page contains at most 50 events by descending event ID. Pass `next` as `after` with the same filters until `next` is null. Equal timestamps do not affect paging. Time filters apply to individual events and may hide one half of a pair.

**Export page as JSON** checks access and reads that page again. If the records changed, review the new page and click again. Sign-out cancels pending downloads and clears the view. Revocation blocks the next read or export. Previously downloaded files stay on the device until deleted. Protect the files and backups containing this history.

## Review reports

Open **Reports** for the oldest 25 pending [chat reports](social.md#reporting-a-message). `admin.reports` exposes only the reported message, its sender and message IDs and the time of the report. **Dismiss** keeps the message. **Remove** replaces the original text and hides the message from all future chat reads. Both actions close the report. Refresh to check the next cases.

`admin.resolve` accepts `{"message_id":23,"decision":"remove"}` or a decision of `dismiss`. Repeating the same decision returns `{"changed":false}`. A different decision returns 409. Cases disappear when their message leaves history or the group is disbanded. A missing case returns 404.

## Manage players

**Overview** shows accounts, disabled accounts, active account sessions, queue size and match counts. **Refresh** checks readiness and reloads the overview and current tab. These are snapshots. Outside **Incidents**, event times use the browser’s local time zone. Budget months use UTC.

- **Players** lists up to 25 accounts per page in ascending ID order. Search by a literal prefix of up to 32 lowercase ASCII letters, digits or underscores. **Clear** returns to the first unfiltered page.
- Select a player name to see active account sessions with creation and expiry times. Every change requires confirmation. Check the name and account ID before proceeding.
- **Revoke all sessions** invalidates account sessions while allowing another login. **Disable player** also blocks login and removes the player from the queue and releases their temporary party seat. **Enable player** permits new logins without restoring old sessions. Guest WebSockets are separate.
- **Audit log** shows up to 50 recent player access and session changes, newest first. A lost response can follow a committed change. Check the log and player state before retrying.

## Manage the monthly budget

**Budget** uses [illustrative USD rates](budget.md) for the current game database. It never collects payments or starts virtual machines. Match admission is enforced by the server. A fresh database runs in self-hosted mode with no match limit.

1. Under **Estimate capacity**, choose Shared or Dedicated, enter 1–100 whole units and set total storage, egress and backup in GiB. **Get estimate** shows the server’s cost breakdown and slots without reserving anything. High availability adds standby costs without extra slots.
2. Under **Match policy**, enter a monthly cap in dollars, from $0 to $1,000,000 and at least the amount already reserved. Select **Limit matches to reserved slots**, then **Review policy** and **Apply policy**. **This blocks new matches immediately if no slots are free.** Ready checks and matches in play occupy slots. Existing games can finish.
3. Get a fresh estimate after a policy change or refresh. Review the total and confirm **Reserve slots**. Reservations are final at the full monthly rate, even late in the month. A changed policy, price or UTC month requires a refresh and a new estimate.
4. Check the remaining budget and free slots separately. With limits on, the console shows the highest warning reached at 70%, 90% or 100%. A zero cap counts as 100%. At the start of each UTC month, spending and slots reset. The policy persists. Reserve again to admit new matches or clear the checkbox and confirm the change to restore unrestricted admission.

The console checks the receipt against the request ID, month, quoted price and slot count. If the receipt is missing, incomplete or inconsistent, use **Retry reservation** to send the same request with its original ID. This works across console tabs and **Refresh**. Reloading the page or signing out discards the request. Check **Budget events** before starting a new reservation, which uses a new ID.

The console shows a confirmed policy change immediately. If the history request fails, the displayed events may be older than the budget summary. Use **Refresh** before reconciling or exporting events.

**Budget events** covers all months in ascending event ID order. Select an event to inspect its full JSON. **Export page as JSON** downloads the displayed page of up to 50 events, including request IDs, reservation details and the next cursor. Use **Next** and export each page until **End of history**. Keep these files private. They remain on disk after sign-out and cannot replace a [database backup](operations.md).

## Data handling

The console sends the admin token only in the Authorization header of same-origin [admin](../api/admin.json) and [budget](../api/budget.json) RPCs. It uses no browser storage, cookies, analytics or external resources. **Sign out** or reload to clear the in-memory credential and displayed records. The credential remains valid until revoked. To rotate the owner token, change the setting and restart the server.

Use a trusted browser profile. Decline password-saving prompts and keep tokens, account names, session details, report text and audit entries out of recordings and shared logs. Signing out cannot remove copies kept by browser extensions, password managers or network debugging tools.
