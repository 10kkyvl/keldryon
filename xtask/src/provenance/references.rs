use super::*;
use flate2::read::GzDecoder;
use std::{fmt::Write as _, time::Duration};
use tar::Archive;

const PIN_SHA256: &str = "9ffe06079ce6d7e138c2171c3cfb2a790a9747d9a11a94ad1eb1f05e6e7ab64c";
const EXTENSIONS: &str = "rs go cs gd lua ts mts mjs cjs js jsx tsx py svelte html sql css md c h cpp swift kt sh java proto rb yaml yml markdown mdx rst txt t script tmpl jinja erb bash json toml tscn godot svg csproj s mod rockspec conf cmake tex cmd bat";
const MAX_ARCHIVE: u64 = 256 * 1024 * 1024;
type Hits = Vec<(String, usize, String, usize)>;

pub(super) fn pins(root: &Path) -> Result<BTreeMap<String, (String, String)>> {
    let manifest = fs::read_to_string(root.join("tools/upstreams.txt"))?;
    ensure!(
        sha(manifest.as_bytes()) == PIN_SHA256,
        "Review the comparison set before changing its digest"
    );
    let pattern =
        Regex::new(r"^([a-zA-Z0-9_-]+/[a-zA-Z0-9_.-]+)\s+([a-f0-9]{40})\s+([a-f0-9]{64})$")?;
    let mut rows = BTreeMap::new();
    for line in manifest.lines() {
        let captures = pattern.captures(line).context("Invalid reference pin")?;
        ensure!(
            rows.insert(
                captures[1].to_owned(),
                (captures[2].to_owned(), captures[3].to_owned())
            )
            .is_none(),
            "Duplicate reference pin"
        );
    }
    ensure!(!rows.is_empty(), "Empty comparison set");
    Ok(rows)
}

// Pin the content manifest independently of tar metadata and gzip settings.
// Keep the original ASCII JSON representation, including separator spaces.
fn digest(files: &BTreeMap<String, String>) -> Result<String> {
    let mut encoded = String::from("[");
    for (i, (path, hash)) in files.iter().enumerate() {
        if i > 0 {
            encoded.push_str(", ");
        }
        encoded.push('[');
        for c in serde_json::to_string(path)?.chars() {
            if c < '\x7f' {
                encoded.push(c);
            } else {
                for n in c.encode_utf16(&mut [0; 2]) {
                    write!(encoded, "\\u{n:04x}")?;
                }
            }
        }
        write!(encoded, ", \"{hash}\"]")?;
    }
    encoded.push(']');
    Ok(sha(encoded.as_bytes()))
}

fn source(path: &str) -> bool {
    let path = Path::new(path);
    matches!(
        path.file_name().and_then(|s| s.to_str()),
        Some("Dockerfile" | "Makefile" | "README" | "build" | "configure")
    ) || path
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| {
            EXTENSIONS
                .split_ascii_whitespace()
                .any(|candidate| candidate.eq_ignore_ascii_case(ext))
        })
}

// Never extract or execute a reference. Bound even the skipped members.
pub(super) fn compare(
    root: &Path,
    index: &Index,
    repo: &str,
    bytes: impl Read,
    expected: &str,
) -> Result<(usize, Hits)> {
    let mut archive = Archive::new(GzDecoder::new(bytes).take(MAX_ARCHIVE + 1));
    let mut files = BTreeMap::new();
    let mut hits = Vec::new();
    for (i, entry) in archive.entries()?.enumerate() {
        let mut entry = entry?;
        ensure!(
            i < 50000 && entry.raw_file_position().saturating_add(entry.size()) <= MAX_ARCHIVE,
            "Reference archive exceeds review limits"
        );
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let raw = entry.path_bytes();
        let path = std::str::from_utf8(&raw)?;
        if !source(path) {
            continue;
        }
        ensure!(entry.size() <= LIMIT as u64, "Review large reference file");
        let (_, path) = path
            .split_once('/')
            .context("Expected reference directory")?;
        let path = path.to_owned();
        let mut data = Vec::new();
        entry.read_to_end(&mut data)?;
        ensure!(
            files.insert(path.clone(), sha(&data)).is_none(),
            "Duplicate reference entry"
        );
        for (name, a, b) in
            index.matches(&String::from_utf8_lossy(&data), &format!("{repo}/{path}"))
        {
            hits.push((
                privacy::safe_name(root, name),
                a,
                privacy::safe_name(root, &path),
                b,
            ));
        }
    }
    let mut stream = archive.into_inner();
    std::io::copy(&mut stream, &mut std::io::sink())?;
    ensure!(
        stream.limit() != 0,
        "Reference archive exceeds review limits"
    );
    let hash = digest(&files)?;
    ensure!(
        !files.is_empty() && hash == expected,
        "Review upstream files and digest {hash}"
    );
    Ok((files.len(), hits))
}

fn download(repo: &str, revision: &str) -> Result<Vec<u8>> {
    let url = format!("https://codeload.github.com/{repo}/tar.gz/{revision}");
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(60)))
        .build()
        .into();
    for attempt in 0..3 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_secs(attempt));
        }
        if let Ok(mut response) = agent.get(&url).header("Accept-Encoding", "identity").call() {
            ensure!(response.status() == 200, "Unexpected upstream status");
            if let Ok(data) = response
                .body_mut()
                .with_config()
                .limit(35_000_000)
                .read_to_vec()
            {
                return Ok(data);
            }
        }
    }
    bail!("Could not fetch pinned reference {repo}")
}

pub(super) fn all(root: &Path, index: &Index, local: Option<&Path>) -> Result<Value> {
    let mut results = json!({});
    let mut conflicts = 0usize;
    for (repo, (revision, hash)) in pins(root)? {
        let (count, hits) = if let Some(directory) = local {
            let file = directory.join(format!("{}.tar.gz", repo.replace('/', "_")));
            compare(root, index, &repo, fs::File::open(file)?, &hash)?
        } else {
            let bytes = download(&repo, &revision)?;
            compare(root, index, &repo, &bytes[..], &hash)?
        };
        results[&repo] = json!({"revision":revision,"digest":hash,"files":count});
        println!("{repo}: {count} reference files, {} matches", hits.len());
        for (name, a, other, b) in hits.iter().take(20) {
            println!(
                "Review {name} word {} against {repo}/{other} word {}",
                a + 1,
                b + 1
            );
        }
        conflicts += hits.len();
    }
    ensure!(conflicts == 0, "Review {conflicts} matching file pairs");
    Ok(results)
}
