use super::*;
pub(super) struct Client {
    pub(super) lang: String,
    cmd: Command,
}

impl Client {
    fn new(lang: &str, cmd: Command) -> Self {
        Self {
            lang: lang.into(),
            cmd,
        }
    }

    fn binary(lang: &str, folder: &Path, path: &Path) -> Self {
        let mut cmd = Command::new(path);
        cmd.current_dir(folder);
        Self::new(lang, cmd)
    }

    // Compile before the two admission windows begin.
    pub(super) fn prepare(
        name: &str,
        lang: &str,
        root: &Path,
        work: &Path,
        engine: &str,
    ) -> Result<Self> {
        let path = match lang {
            "go" => {
                let path = work.join(format!("go-{name}"));
                success(
                    Command::new("go")
                        .current_dir(root.join("sdk/go"))
                        .args(["build", "-o"])
                        .arg(&path)
                        .arg(format!("./examples/{name}")),
                    180,
                )?;
                path
            }
            "rust" => {
                let sdk = root.join("sdk/rust");
                success(
                    Command::new("cargo").current_dir(&sdk).args([
                        "build",
                        "--locked",
                        "--example",
                        name,
                    ]),
                    240,
                )?;
                let out = success(
                    Command::new("cargo").current_dir(&sdk).args([
                        "metadata",
                        "--format-version=1",
                        "--no-deps",
                        "--locked",
                    ]),
                    20,
                )?;
                let data: Value = serde_json::from_slice(&out.stdout)?;
                Path::new(
                    data["target_directory"]
                        .as_str()
                        .context("Cargo build directory missing")?,
                )
                .join("debug/examples")
                .join(name)
            }
            _ => {
                return Ok(Self::new(
                    lang,
                    example_cmd(root, work, lang, name, engine, false)?,
                ));
            }
        };
        Ok(Self::binary(lang, work, &path))
    }

    pub(super) fn installed(programs: &[(&str, &Path, &[String])]) -> Result<Vec<Self>> {
        ensure!(
            (1..=2).contains(&programs.len()),
            "Expected one or two consumers"
        );
        let mut clients = Vec::with_capacity(programs.len());
        for &(lang, folder, args) in programs {
            ensure!(folder.is_dir(), "Missing consumer directory");
            let (exe, args) = args.split_first().context("Missing executable")?;
            let mut cmd = Command::new(exe);
            cmd.current_dir(folder).args(args);
            clients.push(Client::new(lang, cmd));
        }
        Ok(clients)
    }
    pub(super) fn command(&self) -> Result<Command> {
        let mut cmd = Command::new(self.cmd.get_program());
        cmd.args(self.cmd.get_args()).current_dir(
            self.cmd
                .get_current_dir()
                .context("Missing client directory")?,
        );
        Ok(cmd)
    }
}
