use super::*;
use tempfile::TempDir;

const COMMIT: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const OTHER: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

struct Repo {
    root: std::path::PathBuf,
    dir: TempDir,
    tag: String,
    meta: Value,
    base: &'static str,
    commit: &'static str,
    go: Value,
    annotated: &'static str,
    assets: Vec<Value>,
    writes: Vec<String>,
    interrupt: usize,
    moved: usize,
    drop_after_tag: bool,
}
impl Repo {
    fn new() -> Result<Self> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .to_owned();
        let dir = tempfile::tempdir()?;
        let tag = project_tag(&root)?;
        for n in names(&tag) {
            fs::write(dir.path().join(&n), &n)?
        }
        fs::write(dir.path().join(CHECKSUMS), checksums(dir.path(), &tag)?)?;
        Ok(Self {
            root,
            dir,
            meta: json!({"draft":false,"immutable":false,"tag_name":tag}),
            tag,
            base: COMMIT,
            commit: COMMIT,
            go: Value::Null,
            annotated: COMMIT,
            assets: vec![],
            writes: vec![],
            interrupt: usize::MAX,
            moved: usize::MAX,
            drop_after_tag: false,
        })
    }
    fn ship(&mut self) -> Result<()> {
        let (root, out, tag) = (
            self.root.clone(),
            self.dir.path().to_owned(),
            self.tag.clone(),
        );
        publish(self, &root, &out, &tag, COMMIT, "123")
    }
}
fn object(kind: &str, sha: &str) -> Value {
    json!({"object":{"type":kind,"sha":sha}})
}
fn asset(name: &str, data: &[u8]) -> Value {
    json!({"state":"uploaded","name":name,"digest":digest(data)})
}
impl Api for Repo {
    fn request(&mut self, path: &str, req: Request<'_>) -> Result<Value> {
        let response = match (path, req) {
            ("releases/123", Request::Read) => self.meta.clone(),
            ("git/refs", Request::Tag(info)) => {
                assert_eq!(
                    info,
                    json!({"ref":format!("refs/tags/sdk/go/{}",self.tag),"sha":COMMIT})
                );
                assert!(self.go.is_null());
                self.go = object("commit", COMMIT);
                self.writes.push("tag".into());
                if self.drop_after_tag {
                    self.assets.remove(0);
                }
                self.go.clone()
            }
            ("releases/123/assets?per_page=100&page=1", Request::Read) => {
                json!(vec![json!({"name":"other"}); 100])
            }
            ("releases/123/assets?per_page=100&page=2", Request::Read) => json!(self.assets),
            (_, Request::Upload(data)) => {
                let name = path.strip_prefix("releases/123/assets?name=").unwrap();
                assert!(!self.assets.iter().any(|v| v["name"] == name));
                self.writes.push(name.into());
                let result = asset(name, data);
                self.assets.push(result.clone());
                result
            }
            (_, Request::Read) if path == format!("compare/{COMMIT}...main") => {
                json!({"merge_base_commit":{"sha":self.base}})
            }
            (_, Request::Read) if path == format!("git/ref/tags/{}", self.tag) => {
                object("commit", self.commit)
            }
            (_, Request::Optional) if path == format!("git/ref/tags/sdk/go/{}", self.tag) => {
                self.go.clone()
            }
            (_, Request::Read) if path == format!("git/tags/{OTHER}") => {
                object("commit", self.annotated)
            }
            _ => panic!("Unexpected GitHub API call {path}"),
        };
        if self.writes.len() == self.interrupt {
            bail!("Lost acknowledgement")
        }
        if self.writes.len() == self.moved {
            self.commit = OTHER;
        }
        Ok(response)
    }
}

#[test]
fn lost_response_and_complete_replay() -> Result<()> {
    let mut expected = names(&Repo::new()?.tag);
    expected.extend(["tag".into(), CHECKSUMS.into()]);
    for stop in 1..=expected.len() {
        let mut repo = Repo::new()?;
        repo.interrupt = stop;
        assert_eq!(repo.ship().unwrap_err().to_string(), "Lost acknowledgement");
        assert_eq!(repo.writes, expected[..stop]);
        repo.interrupt = usize::MAX;
        repo.ship()?;
        repo.ship()?;
        assert_eq!(repo.writes, expected);
    }
    Ok(())
}

#[test]
fn preflight_conflicts_have_no_writes() -> Result<()> {
    for which in [
        "draft",
        "immutable",
        "tag_name",
        "commit",
        "base",
        "ref",
        "asset",
        "marker",
        "unity",
        "extra",
        "checksums",
        "metadata",
    ] {
        let mut repo = Repo::new()?;
        let name = names(&repo.tag).pop().unwrap();
        let dir = repo.dir.path();
        match which {
            "commit" => repo.commit = OTHER,
            "base" => repo.base = OTHER,
            "ref" => repo.go = object("commit", OTHER),
            "asset" => repo.assets.push(asset(&name, b"other")),
            "marker" => repo
                .assets
                .push(asset(CHECKSUMS, &fs::read(dir.join(CHECKSUMS))?)),
            "unity" => fs::remove_file(dir.join("keldryon-unity.tgz"))?,
            "extra" => fs::write(dir.join("extra"), "unexpected")?,
            "checksums" => fs::write(dir.join(name), "changed")?,
            "metadata" => repo.tag = "v9.0.0".into(),
            field => repo.meta[field] = json!(true),
        }
        assert!(repo.ship().is_err(), "{which}");
        assert!(repo.writes.is_empty(), "{which}");
    }
    Ok(())
}
#[test]
fn annotated_go_tag() -> Result<()> {
    let mut repo = Repo::new()?;
    repo.go = object("tag", OTHER);
    repo.annotated = OTHER;
    assert!(repo.ship().unwrap_err().to_string().contains("elsewhere"));
    assert!(repo.writes.is_empty());
    repo.annotated = COMMIT;
    repo.ship()?;
    let mut expected = names(&repo.tag);
    expected.push(CHECKSUMS.into());
    assert_eq!(repo.writes, expected);
    Ok(())
}
#[test]
fn moved_tag_and_incomplete_set_stop_writes() -> Result<()> {
    let mut repo = Repo::new()?;
    repo.drop_after_tag = true;
    assert!(
        repo.ship()
            .unwrap_err()
            .to_string()
            .contains("Incomplete SDK")
    );
    assert!(!repo.writes.iter().any(|x| x == CHECKSUMS));
    let order = names(&repo.tag);
    for count in [1, order.len()] {
        let mut repo = Repo::new()?;
        repo.moved = count;
        assert!(repo.ship().unwrap_err().to_string().contains("tag changed"));
        assert_eq!(repo.writes, order[..count]);
    }
    Ok(())
}
