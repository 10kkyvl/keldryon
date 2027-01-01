use super::process::{openssl, probe};
use super::{check_directory, directory, locked, now, random_hex, read, user, write};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

pub(super) const BIN_LIMIT: u64 = 128 << 20;
const FILES: [(&str, u64, u32); 3] = [
    ("keldryon", BIN_LIMIT, 0o500),
    ("manifest", 128, 0o400),
    ("manifest.sig", 1024, 0o400),
];

pub(super) fn number(version: &str) -> Result<[u32; 3]> {
    let mut parts = version.split('.');
    let mut result = [0; 3];
    for n in &mut result {
        let s = parts.next().unwrap_or_default();
        ensure!(
            (1..=9).contains(&s.len())
                && (s == "0" || !s.starts_with('0'))
                && s.bytes().all(|b| b.is_ascii_digit()),
            "invalid version"
        );
        *n = s.parse()?;
    }
    ensure!(parts.next().is_none(), "invalid version");
    Ok(result)
}

pub(super) fn slot_version(slot: &str) -> Result<&str> {
    let (version, suffix) = slot
        .strip_prefix("slot-")
        .and_then(|n| n.split_once('-'))
        .ok_or_else(|| anyhow::anyhow!("invalid slot name"))?;
    ensure!(
        suffix.len() == 16
            && suffix
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "invalid slot name"
    );
    number(version)?;
    Ok(version)
}

fn signature_size(key: &[u8]) -> Result<usize> {
    let description = openssl(&["rsa", "-pubin", "-noout", "-text"], &[], key)?;
    let bits = std::str::from_utf8(&description)
        .ok()
        .and_then(|s| s.split_once("Public-Key: ("))
        .and_then(|(_, s)| s.split_once(" bit)"))
        .and_then(|(n, _)| n.parse::<usize>().ok())
        .unwrap_or_default();
    ensure!(
        (2048..=8192).contains(&bits),
        "expected RSA public key (2048–8192 bits)"
    );
    Ok(bits.div_ceil(8))
}

pub(super) fn init(root: &Path, public_key: &Path) -> Result<Value> {
    user()?;
    let key = read(public_key, 8192, None)?;
    signature_size(&key)?;
    let canonical = openssl(&["rsa", "-pubin", "-pubout"], &[], &key)?;
    directory(root)?;
    let fd = locked(root)?;
    write(&root.join("public.pem"), &canonical, 0o400)?;
    fd.sync_all()?;
    Ok(json!({"current":null,"previous":null}))
}

pub(super) fn manifest(version: &str, binary: &[u8]) -> String {
    format!("keldryon {version} {:x}\n", Sha256::digest(binary))
}

pub(super) fn prepare(bundle: &Path, version: &str) -> Result<Value> {
    number(version)?;
    let fd = locked(bundle)?;
    let data = read(&bundle.join("keldryon"), BIN_LIMIT, None)?;
    write(
        &bundle.join("manifest"),
        manifest(version, &data).as_bytes(),
        0o600,
    )?;
    fd.sync_all()?;
    Ok(json!({"version":version}))
}

fn verify(root: &Path, slot: &Path, version: &str) -> Result<()> {
    check_directory(slot)?;
    let expected = manifest(
        version,
        &read(&slot.join("keldryon"), BIN_LIMIT, Some(0o500))?,
    );
    ensure!(
        read(&slot.join("manifest"), 128, Some(0o400))? == expected.as_bytes(),
        "artifact, version or digest mismatch"
    );
    let sig = slot.join("manifest.sig");
    let pin = root.join("public.pem");
    // dgst may accept trailing signature bytes. Enforce the exact modulus length first.
    let size = signature_size(&read(&pin, 8192, Some(0o400))?)?;
    ensure!(
        read(&sig, 1024, Some(0o400))?.len() == size,
        "invalid signature size"
    );
    openssl(
        &["dgst", "-sha256", "-verify"],
        &[&pin, Path::new("-signature"), &sig],
        expected.as_bytes(),
    )?;
    Ok(())
}

struct Active {
    slot: String,
    previous: Option<String>,
    high: [u32; 3],
}

fn active(root: &Path) -> Result<Option<Active>> {
    read(&root.join("public.pem"), 8192, Some(0o400))?;
    let target = match fs::read_link(root.join("current")) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        other => other?,
    };
    let slot = target
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("invalid slot name"))?;
    let version = slot_version(slot)?;
    let path = root.join(slot);
    verify(root, &path, version)?;
    let receipt = read(&path.join("receipt"), 192, Some(0o400))?;
    let text = std::str::from_utf8(&receipt)
        .ok()
        .and_then(|s| s.strip_suffix('\n'))
        .ok_or_else(|| anyhow::anyhow!("invalid receipt"))?;
    let fields: Vec<_> = text.split(' ').collect();
    let [time, action, label, origin] = fields.as_slice() else {
        anyhow::bail!("invalid receipt")
    };
    ensure!(
        !time.is_empty() && time.bytes().all(|b| b.is_ascii_digit()) && *label == version,
        "invalid receipt"
    );
    let release = number(version)?;
    let (previous, high) = match *action {
        "rollback" => {
            let high = number(slot_version(origin)?)?;
            ensure!(high > release, "invalid rollback receipt");
            (None, high)
        }
        "install" if *origin == "-" => (None, release),
        "install" => {
            ensure!(
                number(slot_version(origin)?)? < release,
                "invalid install receipt"
            );
            (Some((*origin).to_owned()), release)
        }
        _ => anyhow::bail!("invalid receipt"),
    };
    Ok(Some(Active {
        slot: slot.to_owned(),
        previous,
        high,
    }))
}

pub(super) fn status(root: &Path) -> Result<Value> {
    let _lock = locked(root)?;
    let Some(selection) = active(root)? else {
        return Ok(json!({"current":null,"previous":null}));
    };
    let current = slot_version(&selection.slot)?;
    let previous = selection
        .previous
        .as_deref()
        .map(slot_version)
        .transpose()?;
    Ok(json!({"current":current,"previous":previous}))
}

pub(super) fn install(root: &Path, bundle: &Path, version: &str) -> Result<Value> {
    activate(root, Some(bundle), version, |from, to| fs::rename(from, to))
}

pub(super) fn rollback(root: &Path, version: &str) -> Result<Value> {
    activate(root, None, version, |from, to| fs::rename(from, to))
}

pub(super) fn activate(
    root: &Path,
    bundle: Option<&Path>,
    version: &str,
    replace: impl FnOnce(&Path, &Path) -> std::io::Result<()>,
) -> Result<Value> {
    let wanted = number(version)?;
    let root = std::path::absolute(root)?;
    let fd = locked(&root)?;
    let selection = active(&root)?;
    let current = selection.as_ref().map(|s| s.slot.as_str());
    let (action, source, previous) = if let Some(folder) = bundle {
        ensure!(
            selection.as_ref().is_none_or(|s| wanted > s.high),
            "version must increase"
        );
        ensure!(folder.symlink_metadata()?.is_dir(), "invalid bundle");
        for entry in fs::read_dir(folder)? {
            let name = entry?.file_name();
            ensure!(
                FILES.iter().any(|(file, _, _)| name == *file),
                "unexpected bundle file"
            );
        }
        (
            "install",
            folder.to_owned(),
            current.map(slot_version).transpose()?,
        )
    } else {
        let name = selection
            .as_ref()
            .and_then(|s| s.previous.as_deref())
            .ok_or_else(|| anyhow::anyhow!("no matching rollback"))?;
        ensure!(slot_version(name)? == version, "no matching rollback");
        let folder = root.join(name);
        verify(&root, &folder, version)?;
        ("rollback", folder, None)
    };
    let slot_name = format!("slot-{version}-{}", random_hex::<8>()?);
    let slot = root.join(&slot_name);
    let link = root.join(format!("{slot_name}.next"));
    let pointer = root.join("current");
    directory(&slot)?;
    let mut linked = false;
    let result = (|| -> Result<()> {
        for (name, limit, mode) in FILES {
            write(
                &slot.join(name),
                &read(&source.join(name), limit, None)?,
                mode,
            )?;
        }
        verify(&root, &slot, version)?;
        probe(&slot.join("keldryon"))?;
        verify(&root, &slot, version)?;
        // Receipt and executable are committed by the same pointer replacement.
        let receipt = format!("{} {action} {version} {}\n", now()?, current.unwrap_or("-"));
        write(&slot.join("receipt"), receipt.as_bytes(), 0o400)?;
        locked(&slot)?.sync_all()?;
        symlink(&slot_name, &link)?;
        linked = true;
        fd.sync_all()?;
        replace(&link, &pointer)?;
        Ok(())
    })();
    if let Err(error) = result {
        // An ambiguous rename must never remove a committed target.
        let uncommitted = match fs::read_link(&pointer) {
            Ok(path) => path != Path::new(&slot_name),
            Err(e) => e.kind() == std::io::ErrorKind::NotFound,
        };
        if uncommitted {
            if linked {
                fs::remove_file(&link)?;
            }
            fs::remove_dir_all(&slot)?;
        }
        return Err(error);
    }
    fd.sync_all()
        .map_err(|_| anyhow::anyhow!("switched, durability uncertain, check status"))?;
    Ok(json!({"current":version,"previous":previous}))
}
