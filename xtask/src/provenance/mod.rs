//! Compare public sources with pinned upstream archives locally. A match is a
//! prompt for review. The only outbound requests fetch the approved archives.
mod index;
mod metadata;
mod references;
#[cfg(test)]
mod tests;

use crate::privacy;
use anyhow::{Context, Result, bail, ensure};
use index::Index;
use regex::Regex;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::Path,
};

const RUN: usize = 40;
const LIMIT: usize = 8 * 1024 * 1024;

fn sha(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

pub fn provenance(root: &Path, args: &[String]) -> Result<()> {
    let mut args = args.iter();
    let mut local = None;
    let mut report = None;
    let mut compare = false;
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--report" if report.is_none() => {
                report = Some(root.join(args.next().context("Missing --report path")?))
            }
            "--compare" if local.is_none() => compare = true,
            "--local" if !compare && local.is_none() => {
                local = Some(root.join(args.next().context("Missing --local path")?))
            }
            _ => bail!("Usage: cargo xtask provenance [--local DIR | --compare] [--report FILE]"),
        }
    }
    if let Some(path) = &report {
        ensure!(compare || local.is_some(), "A report requires a comparison");
        ensure!(
            !path.try_exists()? && !path.is_symlink(),
            "Use a fresh report path"
        );
    }
    // The current working file supersedes its indexed blob, including new
    // non-ignored sources. An indexed-only file is still checked.
    let mut files = BTreeMap::new();
    privacy::for_sources(root, |name, data| {
        files.insert(name.to_owned(), data.to_vec());
        Ok(())
    })?;
    let (index, checked) = index::project(root, files)?;
    println!("{} inputs, {} texts indexed", checked.len(), index.len());
    if compare || local.is_some() {
        let refs = references::all(root, &index, local.as_deref())?;
        if let Some(path) = report {
            let mut result = json!({"minimum_words":RUN,"inputs":checked,"references":refs});
            result.sort_all_objects();
            let mut output = tempfile::NamedTempFile::new_in(
                path.parent().context("Missing report directory")?,
            )?;
            serde_json::to_writer_pretty(&mut output, &result)?;
            output.write_all(b"\n")?;
            output.persist_noclobber(path).map_err(|err| err.error)?;
        }
    }
    Ok(())
}
