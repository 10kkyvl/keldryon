//! Verify all entries against the explicit source set before using their bytes.
//! Paths from an archive are never passed through to the filesystem.
use super::*;
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use tar::{Archive, Builder, Header};

pub(super) type Files = BTreeMap<String, Vec<u8>>;

pub(super) fn tarball(files: &Files) -> Result<Vec<u8>> {
    let mut tar = Builder::new(GzEncoder::new(Vec::new(), Compression::best()));
    for (name, data) in files {
        let mut entry = Header::new_ustar();
        entry.set_path(name)?;
        entry.set_mode(0o644);
        entry.set_size(data.len() as u64);
        entry.set_mtime(0);
        entry.set_uid(0);
        entry.set_gid(0);
        entry.set_cksum();
        tar.append(&entry, &data[..])?;
    }
    Ok(tar.into_inner()?.finish()?)
}

pub(super) fn verify_tar(path: &Path, expected: &Files) -> Result<Files> {
    let mut tar = Archive::new(GzDecoder::new(fs::File::open(path)?).take(12_000_001));
    let mut files = Files::new();
    for raw in tar.entries()? {
        let mut member = raw?;
        let name = std::str::from_utf8(&member.path_bytes())?.to_owned();
        let reference = expected
            .get(&name)
            .context("Unexpected SDK archive member")?;
        ensure!(
            member.header().entry_type().is_file()
                && member.size() == reference.len() as u64
                && !files.contains_key(&name),
            "Invalid SDK archive entry"
        );
        let mut data = Vec::new();
        member.read_to_end(&mut data)?;
        ensure!(&data == reference, "SDK archive differs from source");
        files.insert(name, data);
    }
    let mut compressed = tar.into_inner();
    std::io::copy(&mut compressed, &mut std::io::sink())?;
    ensure!(
        compressed.limit() > 0 && files.len() == expected.len(),
        "Invalid SDK archive contents"
    );
    Ok(files)
}

pub(super) fn install_files(dir: &Path, files: Files) -> Result<()> {
    for (name, data) in files {
        let path = dir.join(name);
        fs::create_dir_all(path.parent().context("Missing SDK parent directory")?)?;
        write_new(&path, &data)?;
    }
    Ok(())
}
