//! Compile the SDK in isolation. Editor, player and .NET checks are independent.
use super::peer::Peer;
use super::*;
use crate::process::status;
use std::{
    io::{Seek, Write},
    time::{Duration, Instant},
};
use tempfile::{TempDir, tempfile};

const PRIMARY: &str = "6000.7";
const COMPAT: &str = "2022.3";

fn version(app: &Path, branch: &str) -> Result<String> {
    let info = app.join("Contents/Info.plist");
    ensure!(
        info.is_file(),
        "Expected Unity {branch} app bundle on macOS"
    );
    let out = success(
        Command::new("/usr/bin/plutil")
            .args(["-extract", "CFBundleVersion", "raw", "-o", "-", "--"])
            .arg(info),
        10,
    )?;
    let version = String::from_utf8(out.stdout)?.trim().to_owned();
    ensure!(
        regex::Regex::new(&format!(r"^{}\.\d+f\d+$", regex::escape(branch)))?.is_match(&version),
        "Expected Unity {branch} release"
    );
    Ok(version)
}

fn files(folder: &Path) -> Result<Vec<PathBuf>> {
    let mut paths = fs::read_dir(folder)?
        .map(|entry| entry.map(|f| f.path()))
        .collect::<std::io::Result<Vec<_>>>()?;
    paths.sort();
    Ok(paths)
}

fn compile(package: &Path, work: &Path, app: &Path, version: &str, json_dir: &Path) -> Result<()> {
    let mut content = app.canonicalize()?.join("Contents");
    let mut modules = vec!["UnityEngine.CoreModule.dll"];
    let (runtime, compiler) = if version.starts_with(PRIMARY) {
        content = content.join("Resources/Scripting");
        let sdk = content.join("DotNetSdk");
        let candidates: Vec<_> = files(&sdk.join("sdk"))?
            .into_iter()
            .map(|p| p.join("Roslyn/bincore/csc.dll"))
            .filter(|p| p.is_file())
            .collect();
        ensure!(
            candidates.len() == 1,
            "Expected one bundled compiler in Unity {version}"
        );
        modules.push("UnityEngine.ScriptingModule.dll");
        (sdk.join("dotnet"), candidates[0].clone())
    } else {
        (
            content.join("NetCoreRuntime/dotnet"),
            content.join("DotNetSdkRoslyn/csc.dll"),
        )
    };
    let standard = content.join("NetStandard/ref/2.1.0/netstandard.dll");
    let engine: Vec<_> = modules
        .into_iter()
        .map(|file| content.join("Managed/UnityEngine").join(file))
        .collect();
    ensure!(
        runtime.is_file()
            && compiler.is_file()
            && standard.is_file()
            && engine.iter().all(|p| p.is_file()),
        "Unity {version} missing compiler or reference assemblies"
    );
    for (target, folder) in [("Editor", "Runtime"), ("Player", "Runtime/AOT")] {
        let json = json_dir.join(folder).join("Newtonsoft.Json.dll");
        ensure!(json.is_file(), "Missing {folder}/Newtonsoft.Json.dll");
        let out = work.join(version).join(target);
        fs::create_dir_all(&out)?;
        let mut symbols = "UNITY_STANDALONE;UNITY_STANDALONE_OSX".to_owned();
        if target == "Editor" {
            symbols.push_str(";UNITY_EDITOR;UNITY_EDITOR_OSX");
        }
        for (module, source) in [("Keldryon", "Runtime"), ("Sparks", "Samples~/Sparks")] {
            let mut cmd = Command::new(&runtime);
            clean(&mut cmd, 0)
                .current_dir(&out)
                .arg(&compiler)
                .args([
                    "-noconfig",
                    "-nologo",
                    "-nostdlib+",
                    "-langversion:9",
                    "-target:library",
                ])
                .arg(format!("-define:{symbols}"))
                .arg(format!("-r:{}", standard.display()))
                .arg(format!("-r:{}", json.display()))
                .arg(format!("-out:{module}.dll"));
            // Keep Unity engine types out of the runtime library.
            if module == "Sparks" {
                for library in &engine {
                    cmd.arg(format!("-r:{}", library.display()));
                }
                cmd.arg("-r:Keldryon.dll");
            }
            cmd.args(
                files(&package.join(source))?
                    .into_iter()
                    .filter(|p| p.extension().is_some_and(|x| x == "cs")),
            );
            ensure!(
                status(&mut cmd, 60)?.success()
                    && out.join(format!("{module}.dll")).metadata()?.len() > 0,
                "Unity {target} compiler failed"
            );
        }
        println!("Unity {version} {target} references OK (SDK + Sparks).");
    }
    Ok(())
}

fn editors(
    package: &Path,
    work: &Path,
    main: &str,
    compat: Option<&str>,
    dependency: &str,
) -> Result<()> {
    let manifest: Value = serde_json::from_slice(&fs::read(package.join("package.json"))?)?;
    ensure!(
        manifest["unity"] == COMPAT,
        "Review the Unity compatibility target"
    );
    ensure!(
        package.join("Samples~/Sparks/SparksScene.cs").is_file(),
        "Missing SparksScene.cs"
    );
    let name = "com.unity.nuget.newtonsoft-json";
    let expected = manifest["dependencies"][name]
        .as_str()
        .context("Missing Newtonsoft dependency")?;
    let dep = Path::new(dependency).canonicalize()?;
    let meta: Value = serde_json::from_slice(&fs::read(dep.join("package.json"))?)?;
    ensure!(
        meta["name"] == name && meta["version"] == expected,
        "Point --newtonsoft at the unpacked {name} {expected} package"
    );
    let mut editors = vec![(main, version(Path::new(main), PRIMARY)?)];
    if let Some(legacy) = compat {
        editors.push((legacy, version(Path::new(legacy), COMPAT)?));
    }
    for (app, v) in editors {
        compile(package, work, Path::new(app), &v, &dep)?;
    }
    println!("Reference compilation only. No Unity project build or scene execution.");
    Ok(())
}

struct Dotnet<'a> {
    work: &'a Path,
    checks: PathBuf,
}
impl<'a> Dotnet<'a> {
    fn command(&self) -> Command {
        let mut cmd = Command::new("dotnet");
        clean(&mut cmd, 0)
            .current_dir(&self.checks)
            .env("DOTNET_CLI_HOME", self.work)
            .env("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
            .env("DOTNET_GENERATE_ASPNET_CERTIFICATE", "false")
            .env("DOTNET_NOLOGO", "1")
            .env("DOTNET_CLI_WORKLOAD_UPDATE_NOTIFY_DISABLE", "1");
        cmd
    }
    fn run(&self) -> Command {
        let mut cmd = self.command();
        cmd.arg("bin/Debug/net10.0/Checks.dll");
        cmd
    }
    fn build(root: &Path, work: &'a Path, package: &Path) -> Result<Self> {
        let source = work.join("sdk");
        // Only build the client and sample from this package. Never use test code from a tarball.
        for folder in ["Runtime", "Samples~/Sparks"] {
            let target = source.join(folder);
            fs::create_dir_all(&target)?;
            for path in files(&package.join(folder))? {
                if path.extension().is_some_and(|x| x == "cs") {
                    ensure!(
                        path.is_file() && path.canonicalize()? == path,
                        "Unsafe C# file"
                    );
                    fs::copy(
                        &path,
                        target.join(path.file_name().context("Missing source name")?),
                    )?;
                }
            }
        }
        let this = Self {
            work,
            checks: source.join("Tests~"),
        };
        fs::create_dir(&this.checks)?;
        for file in ["Checks.cs", "Checks.csproj"] {
            fs::copy(
                root.join("sdk/unity/Tests~").join(file),
                this.checks.join(file),
            )?;
        }
        let config = work.join("NuGet.Config");
        fs::write(
            &config,
            "<configuration><packageSources><clear/></packageSources></configuration>",
        )?;
        ensure!(
            status(
                this.command()
                    .args([
                        "build",
                        "--verbosity",
                        "quiet",
                        "--disable-build-servers",
                        "--configfile"
                    ])
                    .arg(config),
                90
            )?
            .success(),
            "Unity .NET build failed"
        );
        ensure!(status(&mut this.run(), 15)?.success(), "C# fixtures failed");
        Ok(this)
    }
}

fn play(root: &Path, work: &Path, engine: &str, dotnet: Option<&Dotnet>, port: u16) -> Result<()> {
    let mut cmd = godot::script(root, work, engine, &root.join("sdk/unity/Tests~/Peer.gd"))?;
    let mut peer = Peer::spawn(clean(&mut cmd, port))?;
    peer.close_input();
    ensure!(
        peer.line(15)?.starts_with("Godot Engine v4.8."),
        "Expected Godot 4.8"
    );
    peer.expect("", 1)?;
    peer.expect("queued", 15)?;
    if let Some(player) = dotnet {
        let out = success(player.run().arg(port.to_string()), 45)?;
        ensure!(
            out.stdout == b"finished v6 second\n" && out.stderr.is_empty(),
            "Unexpected C# result"
        );
    } else {
        println!("Godot queued. Enter Play mode with SparksScene now.");
        std::io::stdout().flush()?;
    }
    peer.expect("finished v6 second", if dotnet.is_some() { 10 } else { 90 })?;
    peer.finish(2)
}

fn cancellation(root: &Path, env: &Env, pg: &Cluster, dotnet: &Dotnet) -> Result<()> {
    let game = Game::start(&binary(root), env)?;
    let players = [game.register()?, game.register()?];
    let (id, tokens) = start_match_with(&game, &players, "sparks")?;
    let count = || rpc_count(&game, &env["KELDRYON_ADMIN_TOKEN"]);
    let before = count()?;
    let mut input = tempfile()?;
    writeln!(input, "{id}\n{}", tokens[0])?;
    input.rewind()?;
    let result = success(
        dotnet
            .run()
            .arg(game.port.to_string())
            .arg("cancel")
            .stdin(input),
        45,
    )?;
    ensure!(
        result.stdout == b"cancelled\n" && result.stderr.is_empty(),
        "C# cancellation failed"
    );
    ensure!(
        count()? == before + 1,
        "Expected just one RPC on cancellation"
    );
    let state = game.call("match.get", json!({"match_id":id}), Some(tokens[1]), 200)?;
    ensure!(
        state["version"] == 1 && state["remaining"] == 9,
        "Cancelled move missing or duplicated"
    );
    game.stop()?;
    ensure!(
        pg.sql_as(
            "loadtest",
            USER,
            "SELECT count(*),sum(version) FROM keldryon.matches"
        )? == "2|7"
            && pg.sql_as(
                "loadtest",
                USER,
                "SELECT count(*) FROM keldryon.wallet_ledger"
            )? == "1",
        "Unexpected C# match or reward count"
    );
    println!("C# cancellation after commit OK, one RPC, version 1, no late result.");
    Ok(())
}

fn verify(root: &Path, work: &Path, engine: &str, dotnet: Option<&Dotnet>) -> Result<()> {
    let (pg, mut env) = project(root, "loadtest")?;
    env.insert("KELDRYON_METRICS".into(), "1".into());
    if dotnet.is_none() {
        env.insert("KELDRYON_PORT".into(), "8031".into());
    }
    let game = Game::start(&binary(root), &env)?;
    play(root, work, engine, dotnet, game.port)?;
    let sql = |q| pg.sql_as("loadtest", USER, q);
    let deadline = Instant::now() + Duration::from_secs(8);
    while sql("SELECT count(*) FROM keldryon.sessions")? != "0" {
        ensure!(Instant::now() < deadline, "Final read and logout missed");
        thread::sleep(Duration::from_millis(50));
    }
    game.stop()?;
    ensure!(
        sql(
            "SELECT m.state,m.version,m.remaining,a.name,b.name,m.winner_id=m.second_id
        FROM keldryon.match_state m
        JOIN keldryon.accounts a ON a.id=m.first_id
        JOIN keldryon.accounts b ON b.id=m.second_id"
        )? == "finished|6|0|sparks_godot|sparks_csharp|t",
        "Unexpected Unity match state"
    );
    ensure!(
        sql(
            "SELECT a.name,w.coins,w.points FROM keldryon.wallet_ledger w
        JOIN keldryon.accounts a ON a.id=w.account_id"
        )? == "sparks_csharp|10|1",
        "Unexpected Unity reward"
    );
    if let Some(player) = dotnet {
        cancellation(root, &env, &pg, player)?;
        println!(
            ".NET + Godot OK, version 6, second player won, one reward. Unity Editor not run."
        );
    } else {
        println!("Godot and PostgreSQL OK. Verify 'Sparks v6 won' in the Unity scene.");
    }
    pg.close()
}

pub fn unity(root: &Path, args: &[String]) -> Result<()> {
    let mut it = args.iter();
    let (mut scene, mut types) = (false, false);
    let (mut app, mut compat, mut json, mut package) = (None, None, None, None);
    let mut engine = "godot";
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--engine" => engine = args_value(&mut it, arg)?,
            "--scene" => scene = true,
            "--types" => types = true,
            "--compile" => app = Some(args_value(&mut it, arg)?),
            "--compat" => compat = Some(args_value(&mut it, arg)?),
            "--newtonsoft" => json = Some(args_value(&mut it, arg)?),
            "--package" => package = Some(args_value(&mut it, arg)?),
            _ => bail!("Unknown Unity check option"),
        }
    }
    ensure!(
        [scene, types, app.is_some(), package.is_some()]
            .into_iter()
            .filter(|on| *on)
            .count()
            <= 1,
        "Choose one Unity mode"
    );
    ensure!(
        app.is_some() || (compat.is_none() && json.is_none()),
        "--compat and --newtonsoft require --compile"
    );
    crate::generate::run(root, &["--check".into()])?;
    let tmp: TempDir = Builder::new().prefix("Keldryon CSharp ").tempdir()?;
    let work = tmp.path();
    let source = root.join("sdk/unity");
    if let Some(app) = app {
        return editors(
            &source,
            work,
            app,
            compat,
            json.context("--compile requires --newtonsoft DIR")?,
        );
    }
    let package = if let Some(path) = package {
        Path::new(path).canonicalize()?
    } else {
        source
    };
    let dotnet = if scene {
        None
    } else {
        Some(Dotnet::build(root, work, &package)?)
    };
    if types {
        return Ok(());
    }
    verify(root, work, engine, dotnet.as_ref())
}
