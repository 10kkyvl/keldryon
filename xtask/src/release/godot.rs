use super::*;
use crate::clients::{installed_arena, installed_edge};

const SMOKE: &str = r#"extends SceneTree

const Client = preload("res://addons/keldryon/operations.gd")
const Guest = preload("res://addons/keldryon/guest.gd")
const Rotation = preload("res://addons/keldryon/rotation.gd")

func _initialize() -> void:
    run.call_deferred()

func run() -> void:
    var port := OS.get_environment("PORT").to_int()
    var client := Client.new(port)
    var guest := Guest.new()
    root.add_child(client)
    root.add_child(guest)
    root.add_child(Rotation.new(port))
    var reply := await client.rpc_auth_register({"name": "addon_test"})
    if reply == {"status": 503, "error": "database_disabled"} and await exchange(guest, port):
        print("addon=ok")
    guest.close()
    quit()

func exchange(guest: Guest, port: int) -> bool:
    if (await guest.open(port)).get("event") != "hello":
        return false
    if guest.create() != OK or (await guest.next()).get("event") != "joined":
        return false
    var echo := {"event": "message", "room": guest.room, "from": guest.id, "text": "hi"}
    return guest.say(guest.room, "hi") == OK and await guest.next() == echo
"#;

pub(super) fn test(root: &Path, out: &Path, engine: &str, edge: bool) -> Result<()> {
    let bin = install::executable(engine).context("Godot not found. Use --engine PATH.")?;
    let project = tempfile::Builder::new().prefix("Godot SDK ").tempdir()?;
    let dir = project.path();
    let mut zip = ZipArchive::new(fs::File::open(out.join(GODOT))?)?;
    ensure!(
        zip.len() == packages::GODOT.len(),
        "Unexpected Godot archive contents"
    );
    let mut files = archive::Files::new();
    for (index, name) in packages::GODOT.iter().enumerate() {
        let path = format!("addons/keldryon/{name}");
        let reference = read(root, &path)?;
        let mut item = zip.by_index(index)?;
        ensure!(
            item.name() == path
                && item.is_file()
                && !item.is_symlink()
                && item.size() == reference.len() as u64,
            "Invalid Godot SDK entry"
        );
        let mut bytes = Vec::new();
        item.read_to_end(&mut bytes)?;
        ensure!(
            bytes == reference,
            "Godot package differs from the checkout"
        );
        files.insert(path, bytes);
    }
    archive::install_files(dir, files)?;
    fs::write(dir.join("project.godot"), "config_version=5\n")?;
    let path = dir.join("main.gd");
    let args = ["--headless", "--script", "res://main.gd"];
    let run_example = |source: &str, marker: &str, timeout: u64| -> Result<()> {
        fs::write(&path, source)?;
        let game = install::guest_server(root)?;
        let result = output(
            command(&bin, dir)
                .args(args)
                .env_clear()
                .env("HOME", dir)
                .env("PORT", game.port.to_string()),
            timeout,
        )?;
        game.stop()?;
        ensure!(
            result.status.success()
                && result.stderr.is_empty()
                && std::str::from_utf8(&result.stdout)?
                    .lines()
                    .any(|line| line == marker),
            "Installed Godot RPC or guest check failed"
        );
        Ok(())
    };
    run_example(SMOKE, "addon=ok", 25)?;
    let examples = root.join("sdk/examples");
    run_example(
        &fs::read_to_string(examples.join("resume.gd"))?,
        "resume=ok",
        30,
    )?;
    let mut command = vec![install::text(&bin)?];
    command.extend(args.map(String::from));
    fs::copy(examples.join("arena.gd"), &path)?;
    installed_arena(root, &[("godot", dir, &command)])?;
    if edge {
        fs::copy(examples.join("edge.gd"), &path)?;
        installed_edge(root, &[("godot", dir, &command)])?;
    }
    Ok(())
}
