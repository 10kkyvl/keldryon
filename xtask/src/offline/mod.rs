//! Owner-only Unix installations. Only fixed diagnostics cross the CLI boundary.
use anyhow::{Context, Result, bail, ensure};
use std::fs::{self, File, Metadata, OpenOptions, TryLockError};
use std::io::{self, IsTerminal, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

mod control;
mod drill;
mod node_upgrade;
mod process;
mod release;
mod upgrade;
pub use node_upgrade::node_upgrade;
pub use upgrade::upgrade;

fn identity(uid: u32, effective: u32, gid: u32, effective_group: u32) -> Result<()> {
    ensure!(
        uid == effective && uid != 0 && gid == effective_group,
        "use an unprivileged account"
    );
    Ok(())
}

pub(crate) fn user() -> Result<()> {
    // SAFETY: Unix identity getters have no preconditions.
    unsafe {
        identity(
            libc::getuid(),
            libc::geteuid(),
            libc::getgid(),
            libc::getegid(),
        )
    }
}

pub(crate) fn private(info: &Metadata, mode: u32) -> Result<()> {
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    ensure!(
        info.uid() == uid && info.mode() & 0o7777 == mode,
        "unsafe ownership or permissions"
    );
    Ok(())
}

fn directory(path: &Path) -> Result<()> {
    fs::DirBuilder::new().mode(0o700).create(path)?;
    Ok(())
}

fn check_directory(path: &Path) -> Result<()> {
    let info = path.symlink_metadata()?;
    ensure!(info.is_dir(), "invalid directory");
    private(&info, 0o700)
}

pub(crate) fn locked(root: &Path) -> Result<File> {
    user()?;
    let fd = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(root)?;
    private(&fd.metadata()?, 0o700)?;
    match fd.try_lock() {
        Ok(()) => Ok(fd),
        Err(TryLockError::WouldBlock) => bail!("installation busy"),
        Err(TryLockError::Error(error)) => Err(error.into()),
    }
}

pub(crate) fn read(path: &Path, limit: u64, mode: Option<u32>) -> Result<Vec<u8>> {
    let fd = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let info = fd.metadata()?;
    ensure!(
        info.is_file() && info.nlink() == 1 && (1..=limit).contains(&info.len()),
        "invalid release file"
    );
    if let Some(mode) = mode {
        private(&info, mode)?;
    }
    let mut data = Vec::with_capacity(info.len() as usize);
    fd.take(info.len() + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 == info.len(), "release file changed");
    Ok(data)
}

pub(crate) fn write(path: &Path, data: &[u8], mode: u32) -> Result<()> {
    let mut fd = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(path)?;
    fd.set_permissions(fs::Permissions::from_mode(mode))?;
    fd.write_all(data)?;
    fd.sync_all()?;
    Ok(())
}

fn now() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}

fn random_hex<const N: usize>() -> Result<String> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|_| anyhow::anyhow!("system randomness unavailable"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

const FILE_ERROR: &str = "local file or process error, check permissions and status";
const CONTROL_ERROR: &str =
    "local file or control state error, verify permissions and release status";

fn report(result: Result<serde_json::Value>, failure: &'static str) -> Result<()> {
    let output = result.map_err(|error| {
        if error.is::<io::Error>() || error.is::<rusqlite::Error>() {
            anyhow::anyhow!(failure)
        } else {
            error
        }
    })?;
    writeln!(io::stdout().lock(), "{output}").context(failure)
}

pub fn releases(root: &Path, args: &[String]) -> Result<()> {
    let words: Vec<_> = args.iter().map(String::as_str).collect();
    let outcome = match words.as_slice() {
        ["--help" | "-h"] => {
            println!(
                "releases init NODE PUBLIC_KEY\nreleases manifest BUNDLE VERSION\nreleases install NODE BUNDLE VERSION\nreleases rollback NODE VERSION\nreleases status NODE\nreleases --test"
            );
            return Ok(());
        }
        ["--test"] => return drill::releases(root),
        ["init", node, key] => release::init(Path::new(node), Path::new(key)),
        ["manifest", folder, version] => release::prepare(Path::new(folder), version),
        ["status", node] => release::status(Path::new(node)),
        ["install", node, folder, version] => {
            release::install(Path::new(node), Path::new(folder), version)
        }
        ["rollback", node, version] => release::rollback(Path::new(node), version),
        _ => bail!("invalid command, see --help"),
    };
    report(outcome, FILE_ERROR)
}

pub fn byos(root: &Path, args: &[String]) -> Result<()> {
    let words: Vec<_> = args.iter().map(String::as_str).collect();
    let outcome = match words.as_slice() {
        ["--help" | "-h"] => {
            println!(
                "byos enroll WORKSPACE PUBLIC_KEY\nbyos request WORKSPACE < PRIVATE_INPUT\nbyos revoke WORKSPACE\nbyos audit WORKSPACE\nbyos compare WORKSPACE CURRENT [--previous PREVIOUS]\nbyos --test\nbyos --offline-test"
            );
            return Ok(());
        }
        ["--test"] => return drill::control(root),
        ["--offline-test"] => return drill::outage(root),
        ["enroll", workspace, key] => control::enroll(Path::new(workspace), Path::new(key)),
        ["audit", workspace] => return control::history(Path::new(workspace), io::stdout().lock()),
        ["revoke", workspace] => control::revoke(Path::new(workspace)),
        ["compare", workspace, current] => control::compare(Path::new(workspace), current, None),
        ["compare", workspace, current, "--previous", previous] => {
            control::compare(Path::new(workspace), current, Some(previous))
        }
        ["request", workspace] => {
            user()?;
            let stdin = io::stdin().lock();
            ensure!(!stdin.is_terminal(), "use private redirected input");
            let mut raw = Vec::new();
            stdin
                .take(control::MAX_INPUT as u64 + 1)
                .read_to_end(&mut raw)
                .context(CONTROL_ERROR)?;
            control::request(Path::new(workspace), &raw)
        }
        _ => bail!("invalid command, see --help"),
    };
    report(outcome, CONTROL_ERROR)
}
