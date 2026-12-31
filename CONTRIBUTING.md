# Contributing

Use stable Rust 1.99.1 as the tested baseline with rustfmt and Clippy, Git, Python 3.11+ and curl on Linux or macOS. Fetch dependencies through Cargo using the lockfile. Start with the [quickstart](README.md). Run `python3 tools/check.py` before review. No private board or personal files are needed.

Discuss significant changes in a reproducible, sanitized proposal before sending a focused diff. Explain the behavior, alternatives, compatibility and rollback. Keep communication respectful. Report abusive content through the host's reporting controls when available. Keldryon is licensed under the [Apache License 2.0](LICENSE). Public contribution intake awaits moderation contacts.

Prefer direct ownership, bounded work and actionable errors. Format with rustfmt and explain only non-obvious invariants. Reproduce a defect with a failing test, fix it and show the same test passing. Use units for state transitions and actual loopback sockets for wire behavior. Exercise cancellation, overload and reordering for concurrency. Run the separate PostgreSQL check for SQL changes. Ledger writes need replay and race tests.

Check the final diff against commands, configuration, contracts, errors, examples, security, data handling and operational limits. Update [changes](CHANGELOG.md) for user-visible differences, with migration and rollback for breaking changes. For new dependencies give the purpose, maintenance status, license and build-time effects. Include tests run, skipped checks and remaining risks in review. Keep logs, credentials, tickets and personal paths out of reports.

## Keep the guides current

Update the [quickstart](README.md) and the relevant [guides](docs/README.md) alongside a change. Link each new guide from the index. Run `python3 tools/docs.py` to compare the advertised version, operation count, migrations, settings and local links with the checkout. Run changed examples in a clean clone. For RPC changes regenerate the clients with `python3 sdk/generate.py` and review both SDKs.

## Check the tests

Use `python3 -B tools/probe.py --relay` with cached Rust dependencies to test whether a change to the exact sender deadline is caught in an isolated copy.

For game or reward changes, build the current server and run `python3 tools/rules.py` with the PostgreSQL 16 tools described below. It enumerates all complete games under the [Twelve Sparks rules](docs/game.md), tests prohibited takes and replays, reads rejected moves from another process, then checks the ledger, balances and ranking after restart. Derive the expected moves and awards from the rules before changing an assertion. Record a failing input and the reason for a rule change when updating expectations.

With cached Cargo dependencies and PostgreSQL 16, run `python3 -B tools/probe.py --game` to challenge the tests with a fixed 60-second clock, an absent lobby owner and a missing win award. Each change must trigger its specific assertion in a separate run. A broken build or an unrelated test failure leaves the result unverified.

Example bug report (illustrative) — local debug build, Rust 1.99.1 on Linux. Start two synthetic guests, join one room, drop the last socket and rejoin the old code. Expected `no_room`. If it unexpectedly succeeds, provide the sanitized event order, revision and repeat count. For sensitive reports follow [SECURITY.md](SECURITY.md).

## Disposable PostgreSQL check

Run `python3 tools/postgres.py` as a non-root user on Linux or macOS with writable `/tmp`. Use one PostgreSQL 16 installation with `initdb`, `postgres`, `pg_ctl` and `psql` together. The script looks next to `initdb` on `PATH`. To select a specific installation, set `KELDRYON_PG_BIN` to its binary directory, for example `KELDRYON_PG_BIN="$(pg_config --bindir)" python3 tools/postgres.py`. The server and demo run independently of this check.

The script starts its own cluster with TCP disabled and a private Unix socket. It ignores inherited PostgreSQL settings and accepts no connection parameters. It runs the [initial migration](migrations/0001_schema.sql) as an ordinary database owner on two fresh databases. On the second it terminates the session between DDL and commit, checks rollback from a new session and retries. On both it checks that replay preserves the schema version and its original timestamp. Extend the script and its assertions when adding a migration.

Use only synthetic data. The script stops the server and removes its temporary directory on normal exit, errors and handled interruptions. A forced kill can leave a local process or files behind. Only clean up an instance after confirming it belongs to your run.

## Studio operation, cluster and capacity drills

Build the current debug server and use PostgreSQL 16, including `createdb`, `pg_dump` and `pg_restore`. On a non-root Unix account with Python SQLite and `/usr/bin/openssl` run

```sh
python3 tools/releases.py --test
python3 tools/byos.py --test
python3 tools/recovery.py
python3 tools/failover.py
python3 tools/projects.py
```

The [signed update](docs/releases.md) and [controller](docs/byos.md) drills sign temporary copies of the current executable. To exercise **different builds** supply a trusted earlier build as described in [upgrade and rollback](docs/upgrade.md). A first-time contributor does not need one for the main suite. The database drills verify [a fresh cluster](docs/recovery.md), [ownership changes](docs/failover.md) and [project isolation](docs/projects.md). All fault signals target direct children created by the tests.

After a release build run `python3 tools/multiload.py` to reproduce the [two-process benchmark](docs/multiload.md). Timing varies with host contention. This separate benchmark checks a predeclared threshold. CI checks functionality independently of the benchmark.

## Local release inspection

Default Cargo outputs can embed workstation paths. Never distribute the target directory. Use `python3 tools/portable.py` for a local path-remapped release candidate, path scan and demo. This rebuilds the release binary. Recheck after rebuilding normally. Inspect separate debug symbols, package contents, dependency notices and license clearance before any distribution. The scanner is heuristic and no upload is part of these commands.

## Alpha integration

Build the current binary with `cargo build --locked` after every server, migration or console edit. With the PostgreSQL tools above run `python3 tools/alpha.py`. It creates an isolated cluster, applies the embedded migrations, starts the real server and checks HTTP responses against every operation in `api/*.json`. Replay the migrations and restart within the same test to check persistent data. For one module pass its scenario name, for example `python3 tools/alpha.py lobby`. The restart journey runs even in focused mode. Exercise the backup and fresh restore separately via `python3 tools/backup.py --test` with `pg_dump`, `createdb` and `pg_restore` installed alongside the other PostgreSQL tools.

After editing a contract, run `python3 sdk/generate.py` and review the generated diff. The main suite runs the drift check. With Node 26 and TypeScript 7 run `tsc --project sdk/tsconfig.json`, `node --test sdk/test.mjs` and `python3 tools/alpha.py sdk`. The first two check types and simulated responses. The last command runs the [SDK](docs/sdk.md) against the real local server. After changing the console inspect the player search, session revocation, access changes, activity history and sign-out with synthetic accounts.

For relay performance run `cargo build --release --locked` followed by `python3 tools/load.py`. Keep measurements separate from timing-independent acceptance tests.

### Installed clients

Run `python3 -B tools/compat.py --test` before generation and `node --test sdk/compat.mjs` with Node 26. Keep the installed v1 contract and client in `fixtures/compat/v1` unchanged. A breaking change needs a new protocol version, a migration example and a test using the installed client alongside the replacement. Check both request compatibility and strict response readers. See [compatibility](docs/compatibility.md).

### Additional client checks

With the [local PostgreSQL tools](#disposable-postgresql-check) and the current build, run the following commands from the project root.

```sh
python3 -B tools/guest.py --expired
python3 -B tools/alpha.py sdk
python3 -B tools/godot.py --require-engine
python3 -B tools/console_roles.py
```

The [guest client](docs/sdk.md) uses Node 26. The expiry check waits out a real unused ticket. The SDK check covers installed and current clients, slots and inbox delivery. The [Godot check](docs/godot.md) requires Godot 4.8 stable or 4.7.2 on PATH or an explicit `--engine` path. The optional console drill needs Node with Playwright and its Chromium browser. Set `CHROMIUM_EXECUTABLE` to use a trusted local Chromium. It uses a temporary database and headless browser.

## Workers, login and dedicated games

Build once with `cargo build --locked`. Use an unprivileged Unix account. The [worker](docs/arena.md) accepts one bounded JSON assignment on stdin. The test harness supplies it without real credentials. The isolation experiment requires Unix resource limits and a compatible local process monitor. It fails if a required facility is missing.

```sh
python3 -B tools/arena.py
python3 -B tools/arena.py --isolation
```

With the PostgreSQL 16 tools configured, run the following from the same directory.

```sh
python3 -B tools/cluster.py
python3 -B tools/alpha.py auth dispatch
python3 -B tools/alpha.py sdk
python3 -B tools/match_cost.py
```

The [cluster drill](docs/cluster.md) uses private local listeners. The [dispatch check](docs/dispatch.md) runs each gameplay process with an empty environment. The full Alpha run also links studio subjects and plays a regional race. The SDK scenario needs Node 26 and injects lost replies around live calls. The [upgrade drill](docs/upgrade.md) accepts a verified previous 0.3.0 binary with `--from-version 0.3.0`.

## Check the SDKs and HTTP examples

For a quick Rust check use `cargo test --locked`. The full suite reads Cargo manifests with Python's `tomllib` (3.11+). To test the published [profile examples](docs/clients.md), install PostgreSQL 16 tools, Node 26, TypeScript 7, Go 1.26, native Godot 4.8 and Lua 5.4 with LuaSocket, dkjson and luaossl. Follow the [Lua setup](docs/lua.md) for the native modules. Set `KELDRYON_PG_BIN` if the database tools are outside PATH.

```sh
cargo build --locked
python3 -B tools/examples.py
python3 -B tools/examples.py --sdk --engine godot
python3 -B tools/examples.py --guest --engine godot
python3 -B tools/examples.py --replay --engine godot
python3 -B tools/examples.py --rotation --engine godot
(cd sdk/lua && lua test.lua)
(cd sdk/go && go test -race ./... && go vet ./...)
(cd sdk/rust && cargo test --locked && cargo clippy --all-targets --locked -- -D warnings)
```

The first launcher run exercises four direct HTTP examples. The other runs check profile persistence, WebSocket exchange, one receipt per repeated save and recovery after interrupted credential storage. Use a path in place of `godot` if needed. To run one SDK, pass `lua`, `ts`, `go`, `rust` or `godot` after the mode. Without `--engine` a multi-client run omits Godot. All persistent runs check that no sessions remain.

The five SDKs ship as source in this repository. Use the full checkout for client development. The Rust client has its own Cargo manifest and lockfile. Its crate is separate from the server package. Keep generated artifacts in Git. Run `python3 -B sdk/generate.py` after editing `api/*.json`. The generators share `sdk/roles.py`. The TypeScript factories build named methods from the generated scopes. Run `python3 -B sdk/generate.py --check` to detect stale output and `python3 -B tools/compat.py --test` to verify the installed contract.

After installing the site dependencies run `(cd site && node test-calls.mjs)` and `python3 -B site/check-sdk.py --engine godot` from the root. The first compares direct HTTP call arguments. The second runs the generated SDK fragments against a local recorder, verifies the path, body and role, and checks that each SDK recognizes the synthetic 400 response. Only the live scenarios above check game state.

## Documentation site

The [Keldryon website](https://10kkyvl.github.io/keldryon/) is a static SvelteKit project in `site/`. Use Node 26.8.2, npm, Python 3.11+ and Google Chrome. The smoke test uses an isolated headless profile.

```sh
cd site
npm ci --ignore-scripts --no-audit --no-fund
npm run build
npm test
npm run preview
```

Open the printed local address under `/keldryon/`. Restart preview after rebuilding. For interactive UI edits use `npm run dev`. Rebuild after changing server-side Markdown, templates, schemas or downloadable files.

- Edit [guide sources](docs/README.md) and add a corresponding guide in `docs/ru/`. Update both indexes and `site/src/lib/server/menu.js`. Keep heading links stable. For each operation in `api/*.json` update both summaries in `site/src/lib/server/descriptions.js` and check argument examples in `calls.js`. The site reads runnable programs from `sdk/examples/`, each SDK's examples folder and `examples/http/`. The reference uses the same schema and generated naming functions through `site/sdk.py`. Shiki reads the language tags in Markdown and highlights at build time. Add a language tag to each code fence. Keep literal output tagged `text`. Dependabot checks the single Shiki dependency monthly and sends updates through the regular site build and browser tests.
- The interactive room walkthrough uses selected messages from [the v1 fixture](fixtures/v1/room.json). Keep its senders, recipients and example steps aligned with the [room protocol](docs/protocol.md). The walkthrough runs in the browser without opening a socket.
- Edit [public skills](docs/skills.md) under `skills/keldryon-*/SKILL.md` and `SKILL.ru.md`. Keep the folder and frontmatter names identical, the description specific and the instructions safe with synthetic data. Add the guide link and check the download. Each build includes the Markdown, a ZIP with the license, and text indexes for assistants.
- Commit sources and the npm lockfile. The [workflow](https://github.com/10kkyvl/keldryon/blob/main/.github/workflows/check.yml) checks pull requests and pushes. Only the current main revision in the upstream repository can publish `site/build` to GitHub Pages after both CI jobs pass. A failed check leaves the existing site in place. To roll back a published change, revert the affected source commit and pass the same checks. After deployment run `node smoke.mjs --published` from `site/`.

Website assets include locally served fonts and icons. Their notices ship with the generated site. Keep the site free of credentials, telemetry and real player data.
