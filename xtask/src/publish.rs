//! Append verified artifacts to the original release. Only the final checksum file
//! marks a complete publication. Lost acknowledgements are safe to retry.
use crate::release::{CHECKSUMS, checksums, names, project_tag};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    path::Path,
    time::Duration,
};

const REPO: &str = "10kkyvl/keldryon";
enum Request<'a> {
    Read,
    Optional,
    Tag(Value),
    Upload(&'a [u8]),
}
trait Api {
    fn request(&mut self, path: &str, req: Request<'_>) -> Result<Value>;
}

struct Github {
    agent: ureq::Agent,
    auth: String,
}
impl Api for Github {
    fn request(&mut self, path: &str, req: Request<'_>) -> Result<Value> {
        let host = if matches!(req, Request::Upload(_)) {
            "uploads.github.com"
        } else {
            "api.github.com"
        };
        let url = format!("https://{host}/repos/{REPO}/{path}");
        let optional = matches!(req, Request::Optional);
        let mut response = match req {
            Request::Read | Request::Optional => self
                .agent
                .get(&url)
                .header("Authorization", &self.auth)
                .header("Accept", "application/vnd.github+json")
                .call(),
            other => {
                let builder = self
                    .agent
                    .post(&url)
                    .header("Authorization", &self.auth)
                    .header("Accept", "application/vnd.github+json");
                match other {
                    Request::Tag(value) => builder
                        .content_type("application/json")
                        .send(serde_json::to_vec(&value)?),
                    Request::Upload(bytes) => {
                        builder.content_type("application/octet-stream").send(bytes)
                    }
                    _ => unreachable!(),
                }
            }
        }
        .map_err(|_| anyhow::anyhow!("GitHub request failed"))?;
        let status = response.status().as_u16();
        if optional && status == 404 {
            return Ok(Value::Null);
        }
        ensure!(
            matches!(status, 200 | 201),
            "GitHub request failed with HTTP {status}"
        );
        Ok(serde_json::from_slice(
            &response
                .body_mut()
                .with_config()
                .limit(8 * 1024 * 1024)
                .read_to_vec()?,
        )?)
    }
}

fn digest(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}
fn valid_sha(s: &str) -> bool {
    s.len() == 40
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
fn target(api: &mut impl Api, name: &str, optional: bool) -> Result<Option<String>> {
    let mut value = api.request(
        &format!("git/ref/tags/{name}"),
        if optional {
            Request::Optional
        } else {
            Request::Read
        },
    )?;
    if optional && value.is_null() {
        return Ok(None);
    }
    for _ in 0..8 {
        let obj = &value["object"];
        let sha = obj["sha"]
            .as_str()
            .filter(|s| valid_sha(s))
            .context("Invalid Git object")?;
        match obj["type"].as_str() {
            Some("commit") => return Ok(Some(sha.into())),
            Some("tag") => value = api.request(&format!("git/tags/{sha}"), Request::Read)?,
            _ => break,
        }
    }
    bail!("Expected a tag pointing to a commit")
}

struct Release<'a> {
    path: String,
    tag: &'a str,
    commit: &'a str,
    module: String,
    blobs: BTreeMap<String, Vec<u8>>,
}
impl Release<'_> {
    fn check(&self, api: &mut impl Api) -> Result<()> {
        let result = api.request(&self.path, Request::Read)?;
        ensure!(
            result["tag_name"] == self.tag
                && result["draft"] == false
                && result.get("immutable").is_none_or(|x| x == false),
            "Expected a mutable published release"
        );
        ensure!(
            target(api, self.tag, false)?.as_deref() == Some(self.commit),
            "Release tag changed"
        );
        Ok(())
    }
    fn matches(&self, name: &str, item: &Value) -> bool {
        item["name"] == name
            && item["state"] == "uploaded"
            && item["digest"] == digest(&self.blobs[name])
    }
    fn state(&self, api: &mut impl Api) -> Result<(BTreeSet<String>, bool)> {
        self.check(api)?;
        let reference = target(api, &self.module, true)?;
        ensure!(
            reference.as_deref().is_none_or(|s| s == self.commit),
            "Go tag already points elsewhere"
        );
        let mut seen = BTreeSet::new();
        for page in 1..=1000 {
            let batch = api.request(
                &format!("{}/assets?per_page=100&page={page}", self.path),
                Request::Read,
            )?;
            let batch = batch.as_array().context("Missing asset list")?;
            for item in batch {
                let name = item["name"].as_str().context("Missing asset name")?;
                if self.blobs.contains_key(name) {
                    ensure!(
                        seen.insert(name.into()) && self.matches(name, item),
                        "Refusing to replace {name}"
                    );
                }
            }
            if batch.len() < 100 {
                return Ok((seen, reference.is_some()));
            }
        }
        bail!("Unexpected page count")
    }
    fn upload(&self, api: &mut impl Api, name: &str) -> Result<()> {
        self.check(api)?;
        let result = api.request(
            &format!("{}/assets?name={name}", self.path),
            Request::Upload(&self.blobs[name]),
        )?;
        ensure!(
            self.matches(name, &result),
            "Upload verification failed for {name}"
        );
        Ok(())
    }
}

fn publish(
    api: &mut impl Api,
    root: &Path,
    out: &Path,
    tag: &str,
    commit: &str,
    id: &str,
) -> Result<()> {
    ensure!(
        tag == project_tag(root)?
            && valid_sha(commit)
            && !id.is_empty()
            && !id.starts_with('0')
            && id.bytes().all(|c| c.is_ascii_digit()),
        "Release metadata does not match this build"
    );
    let expected = names(tag);
    let mut blobs = BTreeMap::new();
    for entry in fs::read_dir(out)? {
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .ok()
            .context("Unexpected release contents")?;
        ensure!(
            entry.file_type()?.is_file() && (expected.contains(&name) || name == CHECKSUMS),
            "Unexpected release contents"
        );
        blobs.insert(name, fs::read(entry.path())?);
    }
    ensure!(
        blobs.len() == expected.len() + 1,
        "Unexpected release contents"
    );
    ensure!(
        blobs[CHECKSUMS] == checksums(out, tag)?,
        "Invalid checksums"
    );
    let release = Release {
        path: format!("releases/{id}"),
        tag,
        commit,
        module: format!("sdk/go/{tag}"),
        blobs,
    };
    ensure!(
        api.request(&format!("compare/{commit}...main"), Request::Read)?["merge_base_commit"]["sha"]
            == commit,
        "Release commit is outside main"
    );
    let (assets, tagged) = release.state(api)?;
    ensure!(
        !assets.contains(CHECKSUMS) || (tagged && assets.len() == release.blobs.len()),
        "Published release is incomplete"
    );
    for name in &expected {
        if !assets.contains(name) {
            release.upload(api, name)?
        }
    }
    let (assets, tagged) = release.state(api)?;
    ensure!(
        expected.iter().all(|n| assets.contains(n)),
        "Incomplete SDK upload"
    );
    if !tagged {
        api.request(
            "git/refs",
            Request::Tag(json!({"ref":format!("refs/tags/{}",release.module),"sha":commit})),
        )?;
    }
    let (assets, tagged) = release.state(api)?;
    ensure!(
        tagged && expected.iter().all(|n| assets.contains(n)),
        "Incomplete SDK upload"
    );
    if !assets.contains(CHECKSUMS) {
        release.upload(api, CHECKSUMS)?
    }
    let (assets, tagged) = release.state(api)?;
    ensure!(
        tagged && assets.len() == release.blobs.len(),
        "Incomplete release"
    );
    Ok(())
}
pub fn publish_sdk(root: &Path, args: &[String]) -> Result<()> {
    let [directory] = args else {
        bail!("Usage: cargo xtask publish-sdk DIRECTORY")
    };
    let tag = project_tag(root)?;
    ensure!(
        env::var("GITHUB_EVENT_NAME")? == "release"
            && env::var("GITHUB_REPOSITORY")? == REPO
            && env::var("GITHUB_REF")? == format!("refs/tags/{tag}"),
        "Expected a Keldryon release"
    );
    let event: Value = serde_json::from_slice(&fs::read(env::var("GITHUB_EVENT_PATH")?)?)?;
    ensure!(
        event["action"] == "published"
            && event["repository"]["full_name"] == REPO
            && event["release"]["tag_name"] == tag,
        "Expected a release publication event"
    );
    let commit = env::var("GITHUB_SHA")?;
    let agent = ureq::Agent::config_builder()
        .user_agent("keldryon-sdk-release")
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(60)))
        .build()
        .into();
    let mut client = Github {
        agent,
        auth: format!("Bearer {}", env::var("GH_TOKEN")?),
    };
    publish(
        &mut client,
        root,
        Path::new(directory),
        &tag,
        &commit,
        &event["release"]["id"].to_string(),
    )?;
    println!("Verified SDK release {tag} {commit}");
    Ok(())
}

#[cfg(test)]
mod tests;
