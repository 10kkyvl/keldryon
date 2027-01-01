# Build a team game in Rust

Build [Beacons](../examples/custom-rules/game.rs) as a separate server executable. Each of six players owns one beacon. The first team to light all three wins. You can change the roster size, commands, board and victory condition in your own crate. Keldryon still handles the network, authentication, matchmaking, deadlines, storage and awards.

## Try a full match

From the Keldryon root, use stable Rust, Python 3.11+ and the [PostgreSQL 16 tools](../CONTRIBUTING.md). The first build caches the Rust dependencies. The [check](../tools/custom_rules.py) creates a fresh Cargo project, builds it offline, plays over loopback HTTP and removes the project and its disposable database on exit.

```sh
cargo build --locked
python3 -B tools/custom_rules.py
```

Expect `Custom rules OK: 3v3, 4v4, restart, limits, failures and one result`. The check sends a winning command twice concurrently. After a restart each winner has ten coins and each opponent has zero. A separate four-a-side test executable exercises failure and size limits.

## Keep a project to edit

The following commands create a new sibling directory, `../beacons`, and run the guest demo without PostgreSQL. An existing directory is left untouched.

```sh
python3 -B tools/custom_rules.py --create ../beacons &&
cd ../beacons &&
cargo build --offline &&
cargo run --locked -- demo
```

Look for `remaining_tasks=0 remaining_rooms=0`. The new crate uses a path dependency on this checkout. Keep both directories together or update the path in `Cargo.toml`. Edit `src/main.rs` in the new project. Keep its lockfile after the first build. To host persistent matches, follow the [database setup](api.md) with the new binary for both `migrate` and server startup. Migration writes to the selected database. Use a fresh development database.

1. Follow the [team game flow](team-game.md) with two confirmed parties of three. The last acceptance creates the board with six unlit beacons. Read `seats` in order from `team.get`. Your index is the position of your account, starting at zero.
2. Pass the current `match_id`, `version` and a command such as `{"beacon":0}` to `team.move` as that player. Only seat zero can light beacon zero. The host derives the actor from the session. Each accepted command increments the version by one.
3. Seats 0, 4, 1 and 2 acting in that order finish the game at version 4 with `winner_team: 1`. If the response is lost, read `team.get` before trying again. A stale version returns 409 and cannot repeat an award.

## Implement the handler

Implement [`Game`](../src/rules.rs) and return `keldryon::run_with::<Beacons>()` from a synchronous `main`. The server runs one team game per build. Set `API = 1`, a `KEY` of 1–32 lowercase ASCII letters, digits or underscores, a positive `REVISION` and `TEAM_SIZE` from 2 to 4. Use a new key for a new game. Bump the revision when changing semantics or saved data. The build refuses incompatible API versions before serving. Stop new admissions and finish or expire active games and tickets before switching builds or rolling back. Use the same build across nodes.

- `start` receives the ordered roster and returns your typed `State`. Every player can read the board. Keep secrets out.
- `step` receives that roster, the actor's seat index, the saved state and your typed `Command`. Use Serde structs with `deny_unknown_fields`. Both wire values must be JSON objects. Each accepted command triggers one step. There is no background tick.
- Return `Transition { state, winner: None }` to continue or `Some(1)` or `Some(2)` as the winner to finish. Keldryon commits the board, version, result and awards in one transaction. Keep the handler deterministic and free of external effects. A rolled-back step may run again.

| Condition | Effect |
| --- | --- |
| Invalid command shape, over 1,024 bytes or `Fault::Rejected` | 409 `conflict`. Read the latest board and correct the action. |
| `Fault::Unavailable`, crash, timeout, invalid winner, unreadable board or board over 8,192 bytes | 503 `unavailable`. The step is rolled back. Check the trusted build before retrying. |

Sizes count compact UTF-8 JSON bytes. Each invocation runs in a fresh child of the same executable, with an empty environment, private pipes and a 250 ms exchange deadline after spawn. The host terminates a stalled child. This design suits discrete commands. It adds process startup to each step while the game transaction is open.

Only compile reviewed Rust code. The child has the server's OS privileges and no separate memory quota. Install the executable in a trusted directory. Keep startup free of side effects and reserve standard input and output for the host. Players cannot upload handlers or select an executable.
