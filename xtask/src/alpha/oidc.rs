//! Local Keycloak sign-in through Chromium. No user profile, remote Docker
//! context, saved registry credentials or production database is involved.
use super::*;
use std::{
    env,
    io::{Read, Seek},
    net::{SocketAddrV4, TcpListener},
    os::unix::{
        fs::{FileTypeExt, PermissionsExt},
        io::AsRawFd,
        process::CommandExt,
    },
    time::Instant,
};
const IMAGE: &str = "quay.io/keycloak/keycloak:26.8.4";

fn isolated(work: &Path, program: &str) -> Result<Command> {
    let mut cmd = Command::new(program);
    cmd.current_dir(work)
        .env_clear()
        .env("PATH", env::var_os("PATH").context("Missing PATH")?)
        .env("HOME", work)
        .env("TMPDIR", work)
        .stdin(Stdio::null());
    Ok(cmd)
}
struct Provider<'a> {
    work: &'a Path,
    host: String,
    network: Option<String>,
    container: Option<String>,
}
impl Provider<'_> {
    fn docker(&self, args: &[&str]) -> Result<String> {
        let mut cmd = isolated(self.work, "docker")?;
        cmd.env("DOCKER_HOST", &self.host)
            .env("DOCKER_CONFIG", self.work.join("docker"))
            .args(args);
        let r = process::output(&mut cmd, if args[0] == "pull" { 300 } else { 30 })?;
        ensure!(r.status.success(), "Docker {} failed", args[0]);
        Ok(String::from_utf8(r.stdout)?.trim().to_owned())
    }
    fn launch(&mut self, callback: &str, secret: &str, password: &str) -> Result<String> {
        let path = self.work.join("fixture-realm.json");
        let users=["first","second"].map(|username|json!({
            "username":username,"enabled":true,"email":"same@example.invalid","emailVerified":true,
            "firstName":"Same","lastName":"Name","credentials":[{"type":"password","value":password,"temporary":false}]
        }));
        let realm = json!({"realm":"fixture","enabled":true,"sslRequired":"none","loginWithEmailAllowed":false,"duplicateEmailsAllowed":true,
            "clients":[{"clientId":"game","secret":secret,"protocol":"openid-connect","publicClient":false,
            "consentRequired":true,"standardFlowEnabled":true,"directAccessGrantsEnabled":false,"redirectUris":[callback],
            "attributes":{"pkce.code.challenge.method":"S256"}}],"users":users});
        fs::write(&path, serde_json::to_vec(&realm)?)?;
        // Only the single fixture inside the private temporary directory is mounted.
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644))?;
        if self.docker(&["image", "ls", "--quiet", IMAGE])?.is_empty() {
            self.docker(&["pull", IMAGE])?;
        }
        let name = format!("keldryon-oidc-{}", random(8)?);
        let network = self.docker(&[
            "network",
            "create",
            "--driver",
            "bridge",
            "--opt",
            "com.docker.network.bridge.enable_icc=false",
            "--opt",
            "com.docker.network.bridge.enable_ip_masquerade=false",
            &name,
        ])?;
        self.network = Some(network.clone());
        let mount = format!(
            "type=bind,src={},dst=/opt/keycloak/data/import/fixture-realm.json,readonly",
            path.display()
        );
        let id = self.docker(&[
            "run",
            "--detach",
            "--rm",
            "--pull",
            "never",
            "--name",
            &name,
            "--network",
            &network,
            "--publish",
            "127.0.0.1::8080",
            "--log-driver",
            "none",
            "--mount",
            &mount,
            IMAGE,
            "start-dev",
            "--import-realm",
        ])?;
        self.container = Some(id.clone());
        let addr = self
            .docker(&["port", &id, "8080/tcp"])?
            .parse::<SocketAddrV4>()?;
        ensure!(addr.ip().is_loopback(), "Expected local provider only");
        let issuer = format!("http://{addr}/realms/fixture");
        let discovery = format!("{issuer}/.well-known/openid-configuration");
        let client: ureq::Agent = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(2)))
            .build()
            .into();
        let deadline = Instant::now() + Duration::from_secs(90);
        while !client
            .get(&discovery)
            .call()
            .is_ok_and(|response| response.status() == 200)
        {
            process::check_interrupt()?;
            ensure!(Instant::now() < deadline, "Keycloak did not become ready");
            thread::sleep(Duration::from_millis(500));
        }
        println!("Keycloak 26.8.4 ready on loopback");
        Ok(issuer)
    }
    fn stop(&mut self) -> Result<()> {
        if let Some(id) = &self.container {
            if !self
                .docker(&["ps", "-aq", "--filter", &format!("id={id}")])?
                .is_empty()
            {
                self.docker(&["rm", "-f", id])?;
            }
            self.container = None;
        }
        if let Some(id) = &self.network {
            self.docker(&["network", "rm", id])?;
            self.network = None;
        }
        Ok(())
    }
}
impl Drop for Provider<'_> {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}
fn provider(work: &Path) -> Result<Provider<'_>> {
    let host = if let Ok(host) = env::var("DOCKER_HOST")
        && !host.is_empty()
    {
        host
    } else {
        let r = process::output(
            Command::new("docker").args([
                "context",
                "inspect",
                "--format",
                r#"{{(index .Endpoints "docker").Host}}"#,
            ]),
            10,
        )?;
        ensure!(r.status.success(), "A local Docker Engine is required");
        String::from_utf8(r.stdout)?.trim().into()
    };
    let socket = host
        .strip_prefix("unix://")
        .context("Select a local Docker Unix socket")?;
    ensure!(
        Path::new(socket).is_absolute() && fs::metadata(socket)?.file_type().is_socket(),
        "Select a local Docker Unix socket"
    );
    fs::create_dir(work.join("docker"))?;
    Ok(Provider {
        work,
        host,
        container: None,
        network: None,
    })
}
fn install(root: &Path, work: &Path) -> Result<()> {
    for name in ["package.json", "package-lock.json", "bridge.mjs"] {
        fs::copy(root.join("examples/oidc").join(name), work.join(name))?;
    }
    fs::copy(root.join("tools/scenarios/oidc.cjs"), work.join("oidc.cjs"))?;
    let result = process::output(
        isolated(work, "npm")?.args([
            "ci",
            "--ignore-scripts",
            "--no-audit",
            "--no-fund",
            "--registry=https://registry.npmjs.org",
            "--userconfig",
            "user.npmrc",
            "--globalconfig",
            "global.npmrc",
        ]),
        120,
    )?;
    ensure!(
        result.status.success(),
        "Could not install the OIDC fixture"
    );
    Ok(())
}
struct Browser<'a> {
    work: &'a Path,
    listener: TcpListener,
    config: Value,
    password: String,
}
impl Browser<'_> {
    fn attempt(&self, test: &str, user: &str, target: Value) -> Result<Value> {
        let mut result = tempfile::tempfile_in(self.work)?;
        let fd = self.listener.as_raw_fd();
        let out = result.as_raw_fd();
        ensure!(
            fd > 2 && out > 2,
            "Expected private callback and result descriptors"
        );
        let data = json!({"fd":fd,"output":out,"config":self.config,"user":user,"password":self.password,"test":test,"target":target});
        let mut input = tempfile::tempfile_in(self.work)?;
        serde_json::to_writer(&mut input, &data)?;
        input.rewind()?;
        let mut cmd = isolated(self.work, "node")?;
        cmd.arg("oidc.cjs").stdin(input);
        for key in [
            "NODE_PATH",
            "CHROMIUM_EXECUTABLE",
            "PLAYWRIGHT_BROWSERS_PATH",
        ] {
            if let Some(value) = env::var_os(key) {
                cmd.env(key, value);
            }
        }
        // SAFETY: Both descriptors remain owned until the child exits. Only
        // async-signal-safe fcntl calls run in the child before exec.
        unsafe {
            cmd.pre_exec(move || {
                for desc in [fd, out] {
                    if libc::fcntl(desc, libc::F_SETFD, 0) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                }
                Ok(())
            });
        }
        let r = process::output(&mut cmd, 35)?;
        if !r.status.success() {
            let stderr = String::from_utf8_lossy(&r.stderr);
            let step = stderr
                .split_whitespace()
                .next_back()
                .filter(|s| s.bytes().all(|c| c.is_ascii_digit()))
                .unwrap_or("setup");
            bail!("OIDC {test} failed at fixture line {step}");
        }
        ensure!(
            r.stdout.is_empty() && r.stderr.is_empty(),
            "Unexpected browser output"
        );
        result.rewind()?;
        let mut buf = Vec::new();
        result.take(16384).read_to_end(&mut buf)?;
        if matches!(test, "cancel" | "refusal" | "unlinked") {
            ensure!(buf.is_empty(), "Unexpected proof");
            return Ok(Value::Null);
        }
        let offered: Value = serde_json::from_slice(&buf)?;
        ensure!(
            offered["provider"] == "studio" && offered["proof"].is_string(),
            "Invalid proof response"
        );
        Ok(json!({"provider":"studio","proof":offered["proof"]}))
    }
}

pub fn oidc(root: &Path, args: &[String]) -> Result<()> {
    ensure!(args.is_empty(), "Usage: cargo xtask oidc");
    let db = Cluster::new()?;
    ensure!(
        db.sql("postgres", "SHOW server_version_num")?
            .parse::<u32>()?
            / 10000
            == 16,
        "Use PostgreSQL 16"
    );
    let work = db.path();
    install(root, work)?;
    let (admin, secret, password) = (random(32)?, random(32)?, random(32)?);
    let env = Env::from([
        ("KELDRYON_HOST".into(), "127.0.0.1".into()),
        ("KELDRYON_PORT".into(), "0".into()),
        ("KELDRYON_ADMIN_TOKEN".into(), admin.clone()),
        (
            "KELDRYON_DATABASE_URL".into(),
            db.url("postgres", "bootstrap"),
        ),
    ]);
    let binary = game::binary(root);
    game::migrate(&binary, &env)?;
    let g = Game::start(&binary, &env)?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let callback = format!("http://{}/callback", listener.local_addr()?);
    let grant = rpc(&g, "admin.grant", json!({"role":"identity"}), &admin)?;
    let account = g.register()?;
    let t = token(&account)?;
    let profile = json!({"owner_id":account["id"]});
    let saved = rpc(
        &g,
        "profile.put",
        add(&profile, json!({"version":0,"data":{"stage":3}})),
        t,
    )?;
    let verify = |user: &Value| -> Result<()> {
        ensure!(
            user["id"] == account["id"]
                && rpc(&g, "profile.get", profile.clone(), token(user)?)? == saved,
            "Profile not preserved"
        );
        Ok(())
    };
    let expired = {
        let mut server = provider(work)?;
        let issuer = server.launch(&callback, &secret, &password)?;
        let config = json!({"issuer":issuer,"clientId":"game","clientSecret":secret,"redirectUri":callback,
            "gameOrigin":format!("http://127.0.0.1:{}",g.port),"identityToken":grant["token"]});
        let browser = Browser {
            work,
            listener,
            config,
            password,
        };
        let counts = || {
            db.sql("postgres","SELECT (SELECT count(*) FROM keldryon.identity_links),
            (SELECT count(*) FROM keldryon.sessions),(SELECT count(*) FROM keldryon.studio_identity_proofs)")
        };
        for test in ["refusal", "cancel"] {
            browser.attempt(test, "first", Value::Null)?;
            ensure!(counts()? == "0|1|0");
            verify(&account)?;
        }
        ensure!(rpc(&g, "auth.identities", json!({}), t)?["links"] == json!([]));
        let proof = browser.attempt("link", "first", account["id"].clone())?;
        let link = rpc(
            &g,
            "auth.link",
            add(&proof, json!({"secret":account["secret"]})),
            t,
        )?;
        ensure!(rpc(&g, "auth.identities", json!({}), t)?["links"] == json!([link]));
        verify(&account)?;
        rpc(&g, "auth.logout", json!({}), t)?;
        browser.attempt("unlinked", "second", Value::Null)?;
        ensure!(counts()? == "1|0|0");
        let fresh = browser.attempt("login", "first", Value::Null)?;
        verify(&g.call("auth.login_external", fresh.clone(), None, 200)?)?;
        g.call("auth.login_external", fresh, None, 401)?;
        ensure!(counts()? == "1|1|0");
        let expired = browser.attempt("login", "first", Value::Null)?;
        println!("OIDC denial, cancellation, distinct subjects, link, login and replay OK");
        server.stop()?;
        expired
    };
    let local = login(&g, &account)?;
    verify(&local)?;
    println!("Waiting for the one-minute studio proof to expire");
    for _ in 0..61 {
        process::check_interrupt()?;
        thread::sleep(Duration::from_secs(1));
    }
    g.call("auth.login_external", expired, None, 401)?;
    ensure!(db.sql("postgres","SELECT count(*) FROM keldryon.studio_identity_proofs WHERE expires_at<=clock_timestamp()")?=="1");
    ensure!(array(&rpc(&g, "auth.sessions", json!({}), token(&local)?)?["sessions"])?.len() == 2);
    ensure!(rpc(&g, "admin.revoke_staff", json!({"id":grant["id"]}), &admin)?["changed"] == true);
    g.stop()?;
    db.close()?;
    println!("Keycloak stopped, local login, saved profile and expired proof rejection OK");
    Ok(())
}
