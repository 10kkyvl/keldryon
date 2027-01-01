//! Developer and operator tools, deliberately separate from the game server.
mod alpha;
mod checks;
mod clients;
mod components;
mod database;
mod game;
mod gateway;
mod generate;
mod offline;
mod packages;
mod pg;
mod privacy;
mod process;
mod provenance;
mod publish;
mod quality;
mod release;

use anyhow::{Result, bail};
use std::{env, process::ExitCode};

const HELP: &str = "Keldryon developer tools
Run cargo xtask COMMAND from the repository root on Linux or macOS.

Start here
  doctor --test             Check local setup using disposable fixtures
  check                     Rust checks, contracts, docs, demo and server archive
  postgres                  Test migrations in a temporary PostgreSQL 16 cluster
  alpha [SCENARIO ...]      Test the persistent API against real local servers
  first-game                Play a complete game with the installed Go SDK
  arena [--isolation]       Start a real-time race without a database

SDKs and documentation
  generate [--check]        Regenerate or compare all six SDKs
  compat --test             Test compatibility with the installed v1 clients
  docs                      Validate guides, skills, links and configuration
  examples  guest  godot  unity  check-sdk  arena-clients  player-session
  samples  pack  bundle  edge  gateway  oidc  console-roles

Game and recovery scenarios
  rules  team-game  matchmaking  custom-rules  tournaments  seasons
  spectators  incidents  projects  admission  assignment  cluster  lobby-room
  arena-rejoin  failover  match-recovery  node-upgrade  upgrade  two-hosts

Measurements and operations
  load  multiload  soak  arena-load  metrics  match-cost
  backup  verify-backup  player-data  releases  byos

Delivery
  startup  probe  privacy  portable  provenance  components  sdk-release
  rebuild  publish-sdk (GitHub release job only)

Build the debug server first with cargo build --locked. See CONTRIBUTING.md
for required SDKs, database utilities and per-command examples.";

fn run() -> Result<()> {
    let root = env::current_dir()?;
    let root = root.as_path();
    let args: Vec<_> = env::args().skip(1).collect();
    let (name, args) = args
        .split_first()
        .map_or(("help", &[][..]), |(n, a)| (n.as_str(), a));
    match name {
        "help" | "--help" | "-h" => {
            println!("{HELP}");
            Ok(())
        }
        "gateway" => gateway::run(root, args),
        "startup" if args.is_empty() => checks::startup(root),
        "guest" => checks::guest(root, args),
        "doctor" => checks::doctor(root, args),
        "console-roles" if args.is_empty() => checks::console(root),
        "generate" => generate::run(root, args),
        "compat" => generate::compat(root, args),
        "check-sdk" => generate::check_sdk(root, args),
        "samples" if args.is_empty() => generate::samples(),
        "upgrade" => offline::upgrade(root, args),
        "releases" => offline::releases(root, args),
        "byos" => offline::byos(root, args),
        "backup" => database::backup(root, args),
        "verify-backup" => database::verify_backup(root, args),
        "player-data" => database::player_data(root, args),
        "recovery" => database::recovery(root, args),
        "privacy" => privacy::run(root, args),
        "portable" if args.is_empty() => privacy::portable(root),
        "projects" => database::projects(root, args),
        "node-upgrade" => offline::node_upgrade(root, args),
        "examples" => clients::examples(root, args),
        "godot" => clients::godot(root, args),
        "pack" => packages::pack(root, args),
        "bundle" => packages::bundle(root, args),
        "first-game" if args.is_empty() => packages::first_game(root),
        "seasons" => database::seasons(root, args),
        "unity" => clients::unity(root, args),
        "tournaments" => database::tournaments(root, args),
        "spectators" => database::spectators(root, args),
        "player-session" => clients::player_session(root, args),
        "incidents" => database::incidents(root, args),
        "arena-clients" => clients::arena_clients(root, args),
        "rules" => database::rules(root, args),
        "edge" => clients::edge(root, args),
        "matchmaking" => database::matchmaking(root, args),
        "load" => database::load(root, args),
        "soak" => database::soak(root, args),
        "sdk-release" => release::sdk_release(root, args),
        "publish-sdk" => publish::publish_sdk(root, args),
        "rebuild" => release::rebuild_cli(root, args),
        "probe" => quality::probe(root, args),
        "docs" => quality::docs(root, args),
        "check" => quality::check(root, args),
        "metrics" => database::metrics(root, args),
        "multiload" => database::multiload(root, args),
        "arena" => clients::arena(root, args),
        "arena-load" => database::arena_load(root, args),
        "alpha" => alpha::alpha(root, args),
        "arena-rejoin" => database::arena_rejoin(root, args),
        "components" => components::components(root, args),
        "match-cost" if args.is_empty() => alpha::alpha(root, &["dispatch".into()]),
        "failover" => database::failover(root, args),
        "assignment" => clients::assignment(root, args),
        "admission" => clients::admission(root, args),
        "provenance" => provenance::provenance(root, args),
        "match-recovery" => database::match_recovery(root, args),
        "cluster" => clients::cluster(root, args),
        "oidc" => alpha::oidc(root, args),
        "lobby-room" => clients::lobby_room(root, args),
        "two-hosts" => database::two_hosts(root, args),
        "custom-rules" => clients::custom_rules(root, args),
        "team-game" => clients::team_game(root, args),
        "postgres" if args.is_empty() => pg::test(root),
        _ => bail!("Unknown command or arguments. Run cargo xtask help."),
    }
}

fn main() -> ExitCode {
    let result = run();
    match process::check_interrupt().and(result) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
