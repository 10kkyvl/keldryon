//! Execute examples from disposable consumers. Only the server process comes
//! from the checkout; the client must load the installed package.
use super::*;
use crate::{
    checks,
    game::{self, Game},
};
use std::os::unix::fs::PermissionsExt;

pub(super) fn executable(name: &str) -> Result<PathBuf> {
    let path = Path::new(name);
    let found = if path.components().count() > 1 {
        path.to_path_buf()
    } else {
        env::split_paths(&env::var_os("PATH").context("Missing PATH")?)
            .map(|dir| dir.join(name))
            .find(|p| {
                p.metadata()
                    .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
            })
            .context("Missing SDK interpreter")?
    };
    Ok(found.canonicalize()?)
}

pub(super) fn guest_server(root: &Path) -> Result<Game> {
    Game::start(&game::binary(root), &checks::local())
}

pub(super) fn marker(cmd: &mut Command, game: &Game, expected: &str, timeout: u64) -> Result<()> {
    let result = run(
        cmd.env("PORT", game.port.to_string()),
        timeout,
        "Installed guest example",
    )?;
    ensure!(
        std::str::from_utf8(&result)?.lines().eq([expected]),
        "Unexpected installed guest result"
    );
    Ok(())
}

pub(super) fn text(path: &Path) -> Result<String> {
    Ok(path.to_str().context("Expected UTF-8 SDK path")?.to_owned())
}
