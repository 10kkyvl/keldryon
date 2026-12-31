# Connect a game with Rust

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
