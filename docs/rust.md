# Connect a game with Rust

For a networked game, configure [HTTPS, WSS and trusted node addresses](gateway.md). Numeric port examples run on loopback.

For a separate project, [install an SDK from GitHub](packages.md). The steps below use the source checkout.

The [SDK crate](https://github.com/10kkyvl/keldryon/tree/main/sdk/rust) uses Rust 2024. Use it on a worker thread because its calls block. For a game beside a `keldryon` checkout, run this from your game's Cargo package.

```sh
cargo add --path ../keldryon/sdk/rust
```

## Load a profile

Run `cargo build --locked` and `python3 -B tools/examples.py --sdk rust` at the Keldryon root with the [database tools](clients.md). Expect `rust level=1`. After `PublicClient::new(port)?.auth_login(...)` pass the returned ID and token to a player client.

```rust
use keldryon_sdk::*;

fn load(port: u16, account: &AuthLoginOutput) -> Result<ProfileGetOutput, Error> {
    let player = PlayerClient::new(port, &account.token)?;
    player.profile_get(&ProfileGetInput { owner_id: account.id })
}
```

Use `Some(false)` to explicitly send false in an optional field. Use `json!` for saved data. Keep `AdminClient` and `ServerClient` in trusted processes. Check `error.status`, `error.code` and `error.outcome_unknown()` before deciding how to recover. When retrying a batch, reuse the saved input and its 32-digit lowercase hexadecimal request ID.

## Open a guest room

Run `python3 -B tools/examples.py --guest rust` without PostgreSQL. Expect `rust guest=ok`. Open `Guest::connect(port)?` and send `GuestCommand::Create`. Read a `GuestEvent` with `recv()`. The client allows six seconds for admission and 65 seconds for an event. A shorter `recv_timeout` is terminal on timeout. Reconnect explicitly and join again with the new ID.

For [secret rotation](auth.md), persist each `Credentials` value atomically. If the last saved record is `Credentials::Pending`, call `resume_rotation` with that record. The [example](https://github.com/10kkyvl/keldryon/blob/main/sdk/rust/examples/rotation.rs) interrupts the final save to exercise recovery.

## Resume a guest after a short disconnect

After building the server, run `python3 -B tools/examples.py --resume rust` from the repository root. Expect `rust resume=ok`. The [two-client example](https://github.com/10kkyvl/keldryon/blob/main/sdk/rust/examples/resume.rs) runs without PostgreSQL.

1. Open both clients with `ResumableGuest::connect(port)?`. Send `ResumableCommand::Create` or `Join` and read `ResumableEvent::Joined` with `recv()?`. Start the `seq` field of `ResumableCommand::Say` at the returned `next` (1). Advance on your own echo. A duplicate returns `ResumableRejection::InvalidSequence`.
2. After a disconnect, keep the same object and call `resume()?` within 15 seconds. The client stores the one-use proof privately and reconnects to the same process. Retry `still_connected` briefly while the previous socket closes. On `invalid_resume`, start a fresh guest and rejoin if the room still exists.
3. Use `info.next` for the next send. When `info.gap` is false, read any missing messages through `info.cursor` using `recv()?`. When true, fetch a full snapshot from the game before applying live events. A v2 room stores up to eight events within 12 KiB.
4. Send `Leave` and receive `Left` before `close()?` to release the seat. Closing the socket alone allows a short return. The original session deadline still applies. Seats disappear on server restart.

## Play an Arena match

Run the [Rust example](https://github.com/10kkyvl/keldryon/blob/main/sdk/rust/examples/arena.rs) with Node 26 as the opponent and [PostgreSQL 16 tools](clients.md). From the repository root after `cargo build --locked`, run `python3 -B tools/arena_clients.py rust`. Expect `rust + ts worker arena=ok`. The launcher swaps lanes, checks both API clocks and removes its temporary database.

After [dispatch](dispatch.md), pass your `player.arena_ticket` response and a trusted `HashMap<String, u16>` of loopback ports to `Arena::connect(match_id, &ticket, &ports)?`. Read `arena.recv()?`, call `arena.send(true)?` and continue reading until `terminal`. Check `winner_id` and use `player.match_get` after settlement for the recorded winner.

For [resumable play](arena.md), call `Arena::active(port, token, match_id)?`. Once ready, pass the next number from your seat to `arena.send_at(true, seq)?`. Drop the handle to release the socket or call `arena.close()` between reads. A subsequent read gives `cancelled`, a disconnect gives `transport` and an expired ticket window gives `ticket_expired` at the RPC.
