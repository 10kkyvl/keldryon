# Contributing

Use stable Rust 1.99.1 as the tested baseline with rustfmt and Clippy, Git, a C compiler, SQLite development headers and curl on Linux or macOS. Fetch dependencies through Cargo using the lockfile. Start with the [quickstart](README.md). Run `cargo xtask check` before review. No private board or personal files are needed.

## Run the Rust tools

Run `cargo xtask help` from the repository root. The [Cargo alias](.cargo/config.toml) builds the private [tool package](xtask/Cargo.toml) with its own lockfile. On Ubuntu install `build-essential pkg-config libsqlite3-dev`. On macOS use the Command Line Tools. The server and SDK packages do not link these tool dependencies.

- Run `cargo xtask check` for the local checks and `cargo xtask postgres` for disposable database migrations. Use `cargo xtask alpha lobby` to focus on invitations, presence and concurrent starts.
- Edit the JSON contracts first. Run `cargo xtask generate` once to regenerate all six SDKs, then `cargo xtask generate --check` and `cargo xtask docs` to catch drift. The guide examples and skill archives are refreshed during the site build.
- For a disconnected rehearsal, first run `cargo fetch --locked` and `cargo fetch --locked --manifest-path xtask/Cargo.toml` while online. Build `cargo build --release --locked --manifest-path xtask/Cargo.toml`. From the same checkout use `xtask/target/release/xtask` in place of `cargo xtask`. Individual checks still need the tools, SDKs or images listed in their guides.

Discuss significant changes in a reproducible, sanitized proposal before sending a focused diff. Explain the behavior, alternatives, compatibility and rollback. Keep communication respectful. Report abusive content through the host's reporting controls when available. Keldryon is licensed under the [Apache License 2.0](LICENSE). Public contribution intake awaits moderation contacts.

Prefer direct ownership, bounded work and actionable errors. Format with rustfmt and explain only non-obvious invariants. Reproduce a defect with a failing test, fix it and show the same test passing. Use units for state transitions and actual loopback sockets for wire behavior. Exercise cancellation, overload and reordering for concurrency. Run the separate PostgreSQL check for SQL changes. Ledger writes need replay and race tests.

Check the final diff against commands, configuration, contracts, errors, examples, security, data handling and operational limits. Update [changes](CHANGELOG.md) for user-visible differences, with migration and rollback for breaking changes. For new dependencies give the purpose, maintenance status, license and build-time effects. Include tests run, skipped checks and remaining risks in review. Keep logs, credentials, tickets and personal paths out of reports.

## Keep the guides current

Update the [quickstart](README.md) and the relevant [guides](docs/README.md) alongside a change. Link each new guide from the index. Run `cargo xtask docs` to compare the advertised version, operation count, migrations, settings and local links with the checkout. Run changed examples in a clean clone. For RPC changes regenerate the clients with `cargo xtask generate` and review all six SDKs.

## Check the tests

Use `cargo xtask probe --relay` with cached Rust dependencies to test whether a change to the exact sender deadline is caught in an isolated copy.

For game or reward changes, build the current server and run `cargo xtask rules` with the PostgreSQL 16 tools described below. It enumerates all complete games under the [Twelve Sparks rules](docs/game.md), tests prohibited takes and replays, reads rejected moves from another process, then checks the ledger, balances and ranking after restart. Derive the expected moves and awards from the rules before changing an assertion. Record a failing input and the reason for a rule change when updating expectations.

With cached Cargo dependencies and PostgreSQL 16, run `cargo xtask probe --game` to challenge the tests with a fixed 60-second clock, an absent lobby owner and a missing win award. Each change must trigger its specific assertion in a separate run. A broken build or an unrelated test failure leaves the result unverified.

Example bug report (illustrative) — local debug build, Rust 1.99.1 on Linux. Start two synthetic guests, join one room, drop the last socket and rejoin the old code. Expected `no_room`. If it unexpectedly succeeds, provide the sanitized event order, revision and repeat count. For sensitive reports follow [SECURITY.md](SECURITY.md).

## Disposable PostgreSQL check

Run `cargo xtask postgres` as a non-root user on Linux or macOS with writable `/tmp`. Use one PostgreSQL 16 installation with `initdb`, `postgres`, `pg_ctl` and `psql` together. The Rust tool looks next to `initdb` on `PATH`. To select a specific installation, set `KELDRYON_PG_BIN` to its binary directory, for example `KELDRYON_PG_BIN="$(pg_config --bindir)" cargo xtask postgres`. The server and demo run independently of this check.

The tool starts its own cluster with TCP disabled and a private Unix socket. It ignores inherited PostgreSQL settings and accepts no connection parameters. It runs the [initial migration](migrations/0001_schema.sql) as an ordinary database owner on two fresh databases. On the second it terminates the session between DDL and commit, checks rollback from a new session and retries. On both it checks that replay preserves the schema version and its original timestamp. Extend the script and its assertions when adding a migration.

Use only synthetic data. The tool stops the server and removes its temporary directory on normal exit, errors and handled interruptions. A forced kill can leave a local process or files behind. Only clean up an instance after confirming it belongs to your run.

## Studio operation, cluster and capacity drills

Build the current debug server and use PostgreSQL 16, including `createdb`, `pg_dump` and `pg_restore`. Choose a build with zlib to [verify compressed Compose dumps](docs/recovery.md#check-a-backup-on-a-schedule). On a non-root Unix account with SQLite and `/usr/bin/openssl` run

```sh
cargo xtask releases --test
cargo xtask byos --test
cargo xtask recovery
cargo xtask failover
cargo xtask match-recovery
cargo xtask admission
cargo xtask projects
```

The [signed update](docs/releases.md) and [controller](docs/byos.md) drills sign temporary copies of the current executable. To exercise **different builds** supply a trusted earlier build as described in [upgrade and rollback](docs/upgrade.md). A first-time contributor does not need one for the main suite. The database drills verify [a fresh cluster](docs/recovery.md), [ownership changes](docs/failover.md) and [project isolation](docs/projects.md). All fault signals target direct children created by the tests.

After a release build run `cargo xtask multiload` to reproduce the [two-process benchmark](docs/multiload.md). Timing varies with host contention. This separate benchmark checks a predeclared threshold. CI checks functionality independently of the benchmark.

## Local release inspection

Default Cargo outputs can embed workstation paths. Never distribute the target directory. Use `cargo xtask portable` for a local path-remapped release candidate, path scan and demo. This rebuilds the release binary. Recheck after rebuilding normally. Inspect separate debug symbols, package contents, dependency notices and license clearance before any distribution. The scanner is heuristic and no upload is part of these commands.

## Alpha integration

Build the current binary with `cargo build --locked` after every server, migration or console edit. With the PostgreSQL tools above run `cargo xtask alpha`. It creates an isolated cluster, applies the embedded migrations, starts the real server and checks HTTP responses against every operation in `api/*.json`. Replay the migrations and restart within the same test to check persistent data. For one module pass its scenario name, for example `cargo xtask alpha lobby`. The restart journey runs even in focused mode. Exercise the backup and fresh restore separately via `cargo xtask backup --test` with `pg_dump`, `createdb` and `pg_restore` installed alongside the other PostgreSQL tools.

After editing a contract, run `cargo xtask generate` and review the generated diff. The main suite runs the drift check. With Node 26 and TypeScript 7 run `tsc --project sdk/tsconfig.json`, `node --test sdk/test.mjs` and `cargo xtask alpha sdk`. The first two check types and simulated responses. The last command runs the [SDK](docs/sdk.md) against the real local server. After changing the console inspect the player search, session revocation, access changes, activity history and sign-out with synthetic accounts.

For relay performance run `cargo build --release --locked` followed by `cargo xtask load`. Keep measurements separate from timing-independent acceptance tests.

### Installed clients

Run `cargo xtask compat --test` before generation and `node --test sdk/compat.mjs` with Node 26. Keep the installed v1 contract and client in `fixtures/compat/v1` unchanged. A breaking change needs a new protocol version, a migration example and a test using the installed client alongside the replacement. Check both request compatibility and strict response readers. See [compatibility](docs/compatibility.md).

### Additional client checks

With the [local PostgreSQL tools](#disposable-postgresql-check) and the current build, run the following commands from the project root.

```sh
cargo xtask guest --expired
cargo xtask alpha sdk
cargo xtask godot --require-engine
cargo xtask console-roles
```

The [guest client](docs/sdk.md) uses Node 26. The expiry check waits out a real unused ticket. The same harness runs a local TCP relay that fragments responses and drops part of an echo. Expect the same cursors as the control on two interrupted runs. No system network settings change. `cargo test --locked demo::resume` covers concurrent claims and rejoining between rooms. Run `cargo test --locked rooms::limits` for byte limits, `cargo test --locked rooms::restore_tests` for reservation deadlines and `cargo test --locked admission` for the source window. The SDK check covers installed and current clients, slots and inbox delivery. The [Godot check](docs/godot.md) requires Godot 4.8 stable or 4.7.2 on PATH or an explicit `--engine` path. The optional console drill needs Node with Playwright and its Chromium browser. Set `CHROMIUM_EXECUTABLE` to use a trusted local Chromium. It uses a temporary database and headless browser.

### Exercise Keycloak sign-in

Build the debug server first. Use a local Docker engine, the PostgreSQL 16 tools above and Node.js 26. In a fresh shell from the checkout, install a separate test browser. The drill installs the [example](examples/oidc/bridge.mjs) from its npm lockfile in a temporary directory.

```sh
docker pull quay.io/keycloak/keycloak:26.8.4
browser=$(mktemp -d)
export PLAYWRIGHT_BROWSERS_PATH="$browser/binaries"
npm install --prefix "$browser" --ignore-scripts --no-audit --no-fund --no-save playwright@1.66.1
"$browser/node_modules/.bin/playwright" install --only-shell chromium
NODE_PATH="$browser/node_modules" cargo xtask oidc
```

The [sign-in drill](docs/auth.md) runs a disposable local provider and synthetic users. No public identity account or provider application registration is needed. After the check discard the temporary browser package directory. Keep the example dependencies out of the server image.

## Workers, login and dedicated games

Build once with `cargo build --locked`. Use an unprivileged Unix account. The [worker](docs/arena.md) accepts one bounded JSON assignment on stdin. The test harness supplies it without real credentials. The isolation experiment requires Unix resource limits and a compatible local process monitor. It fails if a required facility is missing.

```sh
cargo xtask arena
cargo xtask arena --isolation
```

With the PostgreSQL 16 tools configured, run the following from the same directory.

```sh
cargo xtask cluster
cargo xtask alpha auth dispatch
cargo xtask alpha sdk
cargo xtask match-cost
```

The [cluster drill](docs/cluster.md) uses private local listeners. The [dispatch check](docs/dispatch.md) runs each gameplay process with an empty environment. The full Alpha run also links studio subjects and plays a regional race. The SDK scenario needs Node 26 and injects lost replies around live calls. The [upgrade drill](docs/upgrade.md) accepts a verified previous 0.3.0 binary with `--from-version 0.3.0`.

## Check the SDKs and HTTP examples

For a quick Rust check use `cargo test --locked`. To test the published [profile examples](docs/clients.md), install PostgreSQL 16 tools, Node 26, TypeScript 7, Go 1.26, native Godot 4.8 and Lua 5.4 with LuaSocket, dkjson and luaossl. Follow the [Lua setup](docs/lua.md) for the native modules. Set `KELDRYON_PG_BIN` if the database tools are outside PATH.

```sh
cargo build --locked
cargo xtask examples
cargo xtask examples --sdk --engine godot
cargo xtask examples --guest --engine godot
cargo xtask examples --resume --engine godot
cargo xtask arena-clients --engine godot
cargo xtask player-session --engine godot
cargo xtask examples --replay --engine godot
cargo xtask examples --rotation --engine godot
(cd sdk/lua && lua test.lua)
(cd sdk/go && go test -race ./... && go vet ./...)
(cd sdk/rust && cargo test --locked && cargo clippy --all-targets --locked -- -D warnings)
```

The first launcher run exercises four direct HTTP examples. The other runs check profile persistence, WebSocket exchange, one receipt per repeated save and recovery after interrupted credential storage. Use a path in place of `godot` if needed. To run one SDK, pass `lua`, `ts`, `go`, `rust` or `godot` after the mode. Only `cargo xtask examples` omits Godot on a multi-client run without `--engine`. Both Arena and sign-in checks use `godot` from PATH by default. All persistent runs check that no sessions remain.

The six SDKs share one generator. See [GitHub release packages](docs/packages.md) for installation and the v0.4.0 exception for Unity. Use the full checkout for client development. The Rust client has its own Cargo manifest and lockfile. Its crate is separate from the server package. Keep generated artifacts in Git. Run `cargo xtask generate` after editing `api/*.json`. The generators share `xtask/src/generate/schema.rs`. The TypeScript factories build named methods from the generated scopes. Run `cargo xtask generate --check` to detect stale output and `cargo xtask compat --test` to verify the installed contract.

After installing the site dependencies run `(cd site && node test-calls.mjs)` and `cargo xtask check-sdk --engine godot` from the root. The first compares direct HTTP call arguments. The second runs the generated SDK fragments against a local recorder, verifies the path, body and role, and checks that each SDK recognizes the synthetic 400 response. Only the live scenarios above check game state.

## Review sources and notices

For imported code or artwork, record its upstream file, revision, license, required attribution and modifications in the review. For generated files, identify the generator and inputs. Resolve uncertain origin before distribution. A clean automated comparison cannot establish authorship.

Run these commands from a full checkout. Use Cargo and curl. Cargo may fetch locked crates. The comparison downloads public GitHub source archives into temporary storage. It sends no project text.

```sh
cargo xtask components --licenses-only --test
cargo test --locked --manifest-path xtask/Cargo.toml provenance::
cargo xtask provenance --compare --report /tmp/provenance.json
```

Choose a fresh report path outside the checkout. For an offline comparison, replace `--compare` with `--local DIR` and supply every archive as `OWNER_REPO.tar.gz`. Without either option the command only scans local inputs for attribution markers, unexpected binary data and size limits. The regular `cargo xtask check` run includes this local scan and its regression tests.

- Review the Git history of any flagged file and the matching upstream source. The comparison uses Unicode word runs, ignoring case, whitespace and punctuation. A run of 40 consecutive words triggers review. Shorter fragments, renamed identifiers, translations and projects outside the selected set may go undetected. The two lockfile formats share generated dependency metadata. Only specific pairs and matching spans recorded in [the comparison rules](xtask/src/provenance/metadata.rs) are accepted.
- The [comparison set](tools/upstreams.txt) pins the repository, commit and digest of the selected files. For a new reference, inspect the source and review the sorted path and SHA-256 pairs used by `compare`. Update the manifest and its digest together. A missing archive, changed digest or unexplained match stops the job. Restore attribution, comply with the upstream terms, replace the code independently or defer publication until the issue is resolved.
- For a dependency change, inspect the lockfile diff, original terms, subdirectory notices and actual artifact contents. Update the relevant reviewed inputs in [the component pins](xtask/src/components/pins.json) only after this review. Run `cargo xtask components --write-notices` to regenerate the server notices from verified Cargo archives. Inspect the diff and repeat the checks. The full [component inventory](docs/releases.md) also verifies the six SDK packages, packaged skills, Go dependencies, Ubuntu 24.04 Lua test packages, Rust library notices and Debian copyright files.
- The site build checks the emitted modules, three font files, the credits links and the text shipped in `notices.txt`. Review license files against `site/licenses.json` and font digests in `site/verify.mjs` after updates. Verify both language versions.

## Release SDKs on GitHub

Use the same version in the server and Rust SDK manifests and lockfiles, `sdk/unity/package.json`, the README and the changelog. Tags are `vMAJOR.MINOR.PATCH`, optionally followed by `-alpha.N`, `-beta.N` or `-rc.N`. Use the matching Cargo version including any prerelease suffix. The current Go import path supports major versions 0 and 1. Regenerate with `cargo xtask generate` after changing RPCs, the Godot client scripts or the license. This also updates the installable `addons/keldryon` folder.

Rehearse in a full checkout with the five client toolchains above, .NET SDK 10 for Unity, PostgreSQL 16 for installed Arena clients, LuaRocks, Lua 5.4 development headers, unzip and Git. Install the site dependencies once as described below. Choose a new output directory. If Godot is outside PATH, append `--engine PATH`.

```sh
cargo build --locked
cargo test --locked --manifest-path xtask/Cargo.toml
cargo xtask sdk-release --out target/sdk-candidate
```

The first command simulates GitHub responses and lost acknowledgements. The second checks generation, builds the six packages, installs them in disposable projects and renders the guides and skills. Go and Rust install from temporary Git tags. The Unity check unpacks `keldryon-unity.tgz`, compiles its runtime and sample logic with .NET and plays a local match against Godot. The editor and desktop player need separate checks. Tests use a real local server for the guest examples. No release or tag is created on GitHub. In the output, check the files against `SHA256SUMS` and inspect package contents before distribution.

For an authorized release, choose a checked commit on `main` in the upstream repository and publish its matching GitHub Release through the GitHub UI or CLI. A tag push or draft alone does not publish SDKs. The [published event](https://docs.github.com/en/actions/reference/workflows-and-actions/events-that-trigger-workflows#release) also covers prereleases. If a future workflow creates the release with its own [GITHUB_TOKEN](https://docs.github.com/en/actions/concepts/security/github_token), call the publishing steps explicitly. Attaching assets after publication requires mutable releases.

The [workflow](https://github.com/10kkyvl/keldryon/blob/main/.github/workflows/check.yml) builds with read access. Require a successful push check for the exact release commit before creating a GitHub Release. The published event repeats source, package, server, sign-in and site checks. A failure blocks the SDK uploads and Pages deployment. It cannot undo a manually published release or tag. Only the release job can write repository contents. It uploads ten files, creates `sdk/go/vX.Y.Z` at the release commit, verifies remote digests and adds `SHA256SUMS` last. The versioned Markdown and both skill archives stay attached to their release even when Pages advances. No external registry account or token is required.

If interrupted, rerun the failed job within the seven-day artifact retention window or rerun the whole workflow to rebuild. Matching files are skipped. A changed digest, missing file in a completed set or conflicting tag stops the job. Inspect the release before proceeding. Never move an existing tag or replace published assets. For corrections, issue a new version. Verify the [installation steps](docs/packages.md) from GitHub after publication.

## Documentation site

The [Keldryon website](https://10kkyvl.github.io/keldryon/) is a static SvelteKit project in `site/`. Use Node 26.8.2, npm, the Rust tools above and Google Chrome. The smoke test uses an isolated headless profile.

```sh
cd site
npm ci --ignore-scripts --no-audit --no-fund
npm run build
npm test
npm run preview
```

Open the printed local address under `/keldryon/`. Restart preview after rebuilding. For interactive UI edits use `npm run dev`. Rebuild after changing server-side Markdown, templates, schemas or downloadable files.

- Edit [guide sources](docs/README.md) and add a corresponding guide in `docs/ru/`. Update both indexes and `site/src/lib/server/menu.js`. Keep heading links stable. For each operation in `api/*.json` update both summaries in `site/src/lib/server/descriptions.js` and check argument examples in `calls.js`. The site reads runnable programs from `sdk/examples/`, each SDK's examples folder and `examples/http/`. The reference uses the same schema and generated naming functions through `cargo xtask samples`. Shiki reads the language tags in Markdown and highlights at build time. Add a language tag to each code fence. Keep literal output tagged `text`. Dependabot checks the single Shiki dependency monthly and sends updates through the regular site build and browser tests.
- The interactive room walkthrough uses selected messages from [the v1 fixture](fixtures/v1/room.json). Keep its senders, recipients and example steps aligned with the [room protocol](docs/protocol.md). The walkthrough runs in the browser without opening a socket.
- Edit [public skills](docs/skills.md) under `skills/keldryon-*/SKILL.md` and `SKILL.ru.md`. Keep the folder and frontmatter names identical, the description specific and the instructions safe with synthetic data. Add the guide link and check the download. Each build includes the Markdown, a ZIP with the license, and text indexes for assistants.
- Commit sources and the npm lockfile. The [workflow](https://github.com/10kkyvl/keldryon/blob/main/.github/workflows/check.yml) checks pull requests and pushes. The [Pages workflow](https://github.com/10kkyvl/keldryon/blob/main/.github/workflows/pages.yml) runs on the default branch and consumes the tested artifact from that specific successful run. Only the current main revision in the upstream repository can publish `site/build` to GitHub Pages after all required checks pass. A published release at that revision also refreshes Pages after its SDK upload. Older releases keep their own guides without rolling back the site. A failed check leaves the existing site in place. To roll back a published change, revert the affected source commit and pass the same checks. After deployment run `node smoke.mjs --published` from `site/`.

Website assets include locally served fonts and icons. Their notices ship with the generated site. Keep the site free of credentials, telemetry and real player data.

## Interrupted games and operator checks

With the debug build and disposable PostgreSQL 16 run `cargo xtask lobby-room` for revocation, `cargo xtask arena-rejoin` for a replacement worker and `cargo xtask assignment` for lost dispatcher replies. Run `cargo xtask metrics` for a blocked database pool, a controlled game lock, disabled diagnostics and bounded output. CI runs `cargo xtask soak --smoke`. For the [ten-minute load check](docs/benchmarks.md) build with `cargo build --release --locked` and run `cargo xtask soak`.

## Network and team game checks

Build the debug binary first and set up PostgreSQL 16 as above. Use LuaSec 1.2+ (lua-sec on Ubuntu) for TLS with Lua 5.4. The Rust SDK also needs a C compiler and, depending on the target, CMake. The proxy drill needs OpenSSL 3 and Docker. Preload the two test images from the [gateway guide](docs/gateway.md). Replace godot with the engine path as needed.

```sh
cargo xtask custom-rules
cargo xtask team-game
cargo xtask arena-load --smoke
cargo xtask edge --engine godot
cargo xtask sdk-release --out /tmp/keldryon-sdk-check --engine godot --edge
```

Use a fresh output directory. The last command exercises the five network SDKs with TLS. The team game checks all four players and both reward ledgers after restart. The rules example builds a separate Rust project. For the [32-match workload](docs/multiload.md), run cargo build --release --locked and cargo xtask arena-load. The [two-host drill](docs/failover.md) is opt-in. It copies the chosen binary to a dedicated SSH test account and starts one temporary worker there. Run it only on hosts authorized for this test. CI stays local.

Use `cargo xtask matchmaking` for the fixed-seed policy comparison and its live PostgreSQL control. Keep latency eligibility and the distinction between the measured and FIFO queues in sync with the [team protocol](docs/team-game.md).

## Rehearse a studio install

After `cargo build --locked`, use the same disposable PostgreSQL 16 tools as above. Run the source diagnostics from a directory containing the checked-out SDK definitions. The first-game exercise additionally needs Go 1.26. The guest demo still requires only Rust.

```sh
cargo xtask doctor --test
cargo xtask first-game
cargo xtask incidents
cargo xtask player-data --test
cargo xtask seasons
cargo xtask tournaments
cargo xtask spectators
cargo xtask verify-backup --test
cargo xtask byos --offline-test
cargo xtask node-upgrade
```

Run the [previous-client check](docs/upgrade.md) with full Git history and all five toolchains. Compare the [component report](docs/releases.md) with the candidate, including the image built from this checkout. CI keeps both reports outside the release downloads. No production installation is changed. The isolated two-worker rehearsal keeps the schema fixed and tests two signed labels on a single build. It cannot replace the separate upgrade between different binaries.

For the Unity SDK, use a checkout, .NET 10 and Godot 4.8. Run `cargo xtask generate --check` and `cargo xtask unity --engine godot`. Develop against Unity 6.7 LTS and check backward compatibility in a separate Unity 2022.3 LTS project. On macOS follow the [Unity guide](docs/unity.md) for `cargo xtask unity --compile` with `--compat` and `--newtonsoft`. Check Play mode, the desktop player and scene unload separately from C# compilation. For a release rehearsal, install the staged tarball in Package Manager and import Sparks in each project.
