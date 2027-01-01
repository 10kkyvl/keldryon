use super::*;
use crate::clients::{installed_arena, installed_edge};
use zip::{ZipWriter, write::SimpleFileOptions};

const MODULES: [&str; 7] = [
    "keldryon",
    "keldryon.arena",
    "keldryon.codec",
    "keldryon.guest",
    "keldryon.operations",
    "keldryon.websocket",
    "keldryon.wire",
];

// Resolve system dependencies before limiting the lookup path to this install.
const SETUP: &str = r#"
assert(_VERSION == "Lua 5.4")
for _, name in ipairs({"socket", "mime", "dkjson", "openssl.rand", "openssl.digest", "openssl.x509", "ssl"}) do
    require(name)
end
package.path = "tree/share/lua/5.4/?.lua"
package.cpath = ""
"#;

fn revision(version: &str) -> String {
    format!("{}-1", version.replace('-', "."))
}
pub(super) fn filename(version: &str) -> String {
    format!("keldryon-{}.src.rock", revision(version))
}

fn add(zip: &mut ZipWriter<Cursor<Vec<u8>>>, name: &str, data: &[u8]) -> Result<()> {
    zip.start_file(
        name,
        SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .last_modified_time(zip::DateTime::default())
            .unix_permissions(0o644),
    )?;
    zip.write_all(data)?;
    Ok(())
}

pub(super) fn build(root: &Path, out: &Path, version: &str) -> Result<()> {
    let directory = format!("keldryon-{version}");
    let mut source = ZipWriter::new(Cursor::new(Vec::new()));
    add(
        &mut source,
        &format!("{directory}/LICENSE"),
        &read(root, "LICENSE")?,
    )?;
    let mut modules = Vec::new();
    for name in MODULES {
        let path = format!("sdk/lua/{}.lua", name.replace('.', "/"));
        add(
            &mut source,
            &format!("{directory}/{path}"),
            &read(root, &path)?,
        )?;
        modules.push(format!("        [\"{name}\"] = \"{path}\","));
    }
    let module_map = modules.join("\n");
    let revision = revision(version);
    let rockspec = format!(
        r#"package = "keldryon"
version = "{revision}"
source = {{
    url = "{REPO}/archive/refs/tags/v{version}.zip",
    dir = "{directory}",
}}
description = {{
    summary = "Keldryon client for HTTPS and local game servers",
    homepage = "{REPO}",
    license = "Apache-2.0",
}}
dependencies = {{ "lua >= 5.4, < 5.5", "luasocket", "dkjson", "luaossl", "luasec >= 1.2" }}
build = {{
    type = "builtin",
    modules = {{
{module_map}
    }},
}}
"#
    );
    let spec = format!("keldryon-{revision}.rockspec");
    privacy::check(root, &spec, rockspec.as_bytes())?;
    let mut rock = ZipWriter::new(Cursor::new(Vec::new()));
    add(&mut rock, &spec, rockspec.as_bytes())?;
    add(
        &mut rock,
        &format!("v{version}.zip"),
        &source.finish()?.into_inner(),
    )?;
    write_new(&out.join(filename(version)), &rock.finish()?.into_inner())
}

pub(super) fn test(root: &Path, out: &Path, version: &str, edge: bool) -> Result<()> {
    let lua = install::executable("lua5.4").or_else(|_| install::executable("lua"))?;
    // CI uses a symlink. Resolve it before looking up the Lua development headers.
    let lua_dir = lua
        .parent()
        .and_then(Path::parent)
        .context("Missing Lua installation directory")?;
    let work = tempfile::tempdir()?;
    let dir = work.path();
    let file = filename(version);
    fs::copy(out.join(&file), dir.join(&file))?;
    run(
        command("luarocks", dir).args([
            "--lua-version=5.4",
            &format!("--lua-dir={}", install::text(lua_dir)?),
            "--tree=tree",
            "install",
            "--deps-mode=none",
            &file,
        ]),
        60,
        "Install Lua rock",
    )?;
    for source in [
        "test.lua",
        "examples/resume.lua",
        "examples/arena.lua",
        "examples/edge.lua",
    ] {
        let filename = Path::new(source)
            .file_name()
            .context("Missing Lua example name")?;
        fs::copy(root.join("sdk/lua").join(source), dir.join(filename))?;
    }
    run(
        command(&lua, dir).args(["-e", SETUP, "test.lua"]),
        30,
        "Installed Lua tests",
    )?;
    let game = install::guest_server(root)?;
    install::marker(
        command(&lua, dir).args(["-e", SETUP, "resume.lua"]),
        &game,
        "resume=ok",
        30,
    )?;
    game.stop()?;
    let lua = install::text(&lua)?;
    let cmd = |file: &str| [lua.clone(), "-e".into(), SETUP.into(), file.into()];
    installed_arena(root, &[("lua", dir, &cmd("arena.lua"))])?;
    if edge {
        installed_edge(root, &[("lua", dir, &cmd("edge.lua"))])?;
    }
    Ok(())
}
