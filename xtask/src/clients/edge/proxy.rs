use super::*;
use crate::checks::token;
use std::{io::Seek, net::TcpListener};
use tempfile::tempfile;
use wire::Gateway;

pub(super) const NGINX: &str = "nginx:1.30.7-alpine";
const HOST: bool = cfg!(target_os = "linux");

pub(super) fn issue(folder: &Path, ca: bool) -> Result<()> {
    let openssl =
        |args: &[&str]| success(Command::new("openssl").current_dir(folder).args(args), 15);
    fs::create_dir_all(folder.join("live"))?;
    if ca {
        openssl(&[
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-days",
            "2",
            "-subj",
            "/CN=Loopback test CA",
            "-keyout",
            "ca.key",
            "-out",
            "ca.crt",
            "-addext",
            "basicConstraints=critical,CA:TRUE",
            "-addext",
            "keyUsage=critical,keyCertSign,cRLSign",
        ])?;
    }
    openssl(&[
        "req",
        "-newkey",
        "rsa:2048",
        "-nodes",
        "-subj",
        "/CN=localhost",
        "-keyout",
        "privkey.pem",
        "-out",
        "cert.csr",
    ])?;
    fs::write(
        folder.join("extensions"),
        "subjectAltName=DNS:localhost,DNS:play,IP:127.0.0.1\nauthorityKeyIdentifier=keyid,issuer\nsubjectKeyIdentifier=hash\nextendedKeyUsage=serverAuth\n",
    )?;
    openssl(&[
        "x509",
        "-req",
        "-in",
        "cert.csr",
        "-CA",
        "ca.crt",
        "-CAkey",
        "ca.key",
        "-CAcreateserial",
        "-out",
        "fullchain.pem",
        "-days",
        "1",
        "-extfile",
        "extensions",
    ])?;
    for file in ["privkey.pem", "fullchain.pem"] {
        let pending = folder.join("pending");
        fs::copy(folder.join(file), &pending)?;
        fs::rename(pending, folder.join("live").join(file))?;
    }
    Ok(())
}
pub(super) fn docker(args: &[&str]) -> Result<Output> {
    success(Command::new("docker").args(args), 45).context("Docker command failed")
}

fn certificate(api: &Gateway) -> Result<Vec<u8>> {
    let stream = api.connect()?;
    let cert = stream
        .conn
        .peer_certificates()
        .and_then(|c| c.first())
        .context("Missing gateway certificate")?;
    Ok(cert.as_ref().to_owned())
}

pub(super) struct Proxy<'a> {
    pub api: Gateway,
    name: String,
    pub dir: &'a Path,
}

impl Proxy<'_> {
    pub(super) fn run(
        root: &Path,
        dir: &Path,
        upstream: u16,
        standalone: bool,
        check: impl FnOnce(&Proxy<'_>) -> Result<()>,
    ) -> Result<()> {
        let name = format!("keldryon-test-{}", &token()?[..12]);
        let listen = TcpListener::bind(("127.0.0.1", 0))?.local_addr()?.port();
        let mut args = vec!["--port".into(), upstream.to_string()];
        if HOST {
            args.extend(["--listen".into(), listen.to_string()]);
        } else {
            args.extend(
                ["--bind", "0.0.0.0", "--backend", "host.docker.internal"].map(String::from),
            );
        }
        if standalone {
            args.push("--standalone".into());
        }
        let config = dir.join(format!("{name}.conf"));
        fs::write(&config, crate::gateway::render(root, &args)?)?;
        let api = Gateway::new(&fs::read(dir.join("ca.crt"))?, "127.0.0.1", listen)?;
        let mut cmd = Command::new("docker");
        cmd.args(["run", "--rm", "--name", &name, "-d", "--memory=64m"]);
        if HOST {
            cmd.arg("--network=host");
        } else {
            cmd.arg("-p").arg(format!("127.0.0.1:{listen}:8443"));
        }
        cmd.args(["--entrypoint", "nginx", "-v"])
            .arg(format!("{}:/etc/nginx/nginx.conf:ro", config.display()))
            .arg("-v")
            .arg(format!("{}:/run/keldryon:ro", dir.join("live").display()))
            .args([NGINX, "-g", "daemon off;"]);
        success(&mut cmd, 45).context("NGINX launch failed")?;
        let proxy = Proxy { api, name, dir };
        let result = until(|| certificate(&proxy.api).map(|_| true)).and_then(|()| check(&proxy));
        let cleanup = docker(&["rm", "-f", &proxy.name]);
        result?;
        cleanup?;
        Ok(())
    }

    pub(super) fn verify(&self, root: &Path, account: &Value, admin: &str) -> Result<()> {
        let forbid =
            |method: &str, path: &str| self.api.request(method, path, Some(admin), b"{}", 404);
        for path in ["/console/", "/metrics", "/healthz", "/readyz", "/v1/guest"] {
            forbid("GET", path)?;
        }
        for path in ["/v1/ws", "/v1/rpc/auth.me?x=1", "/v1/rpc/unknown.new"] {
            forbid("POST", path)?;
        }
        for op in crate::game::schema(root)?
            .keys()
            .filter(|k| k.starts_with("admin.") || k.starts_with("server."))
        {
            forbid("POST", &format!("/v1/rpc/{op}"))?;
        }
        let rpc = |op: &str, data: Value, token: Option<&str>| -> Result<Value> {
            let body = self.api.request(
                "POST",
                &format!("/v1/rpc/{op}"),
                token,
                &serde_json::to_vec(&data)?,
                200,
            )?;
            Ok(serde_json::from_slice(&body)?)
        };
        let canary = token()?;
        let login = rpc(
            "auth.login",
            json!({"name":account["name"],"secret":account["secret"]}),
            None,
        )?;
        let bearer = login["token"].as_str().context("Missing gateway session")?;
        let id = &login["id"];
        rpc(
            "profile.put",
            json!({"owner_id":id,"version":0,"data":{"proof":canary}}),
            Some(bearer),
        )?;
        ensure!(
            rpc("profile.get", json!({"owner_id":id}), Some(bearer))?["data"]
                == json!({"proof":canary}),
            "Profile read through gateway failed"
        );
        let prior = certificate(&self.api)?;
        issue(self.dir, false)?;
        docker(&["exec", &self.name, "nginx", "-t"])?;
        docker(&["kill", "-s", "HUP", &self.name])?;
        until(|| Ok(certificate(&self.api)? != prior))?;
        ensure!(
            rpc("auth.me", json!({}), Some(bearer))?["id"] == account["id"],
            "Login lost on rotation"
        );
        let out = docker(&["logs", &self.name])?;
        let logs = [out.stdout, out.stderr].concat();
        for secret in [
            &canary,
            admin,
            bearer,
            account["secret"].as_str().context("Missing test login")?,
        ] {
            ensure!(
                !secret.is_empty() && !logs.windows(secret.len()).any(|w| w == secret.as_bytes()),
                "Gateway logged private data"
            );
        }
        println!("NGINX login, profile, private routes, certificate rotation and logs OK");
        Ok(())
    }

    pub(super) fn probe(&self, program: &Path, mut spec: Value) -> Result<()> {
        // The player receives only a public CA, temporary login name and optional test tickets.
        let mut cmd = Command::new("docker");
        cmd.args([
            "run",
            "--rm",
            "-i",
            "--memory=64m",
            "--read-only",
            "--user=65532:65532",
            "--cap-drop=ALL",
            "-v",
        ])
        .arg(format!("{}:/edge-player:ro", program.display()));
        spec["ca"] = json!(fs::read_to_string(self.dir.join("ca.crt"))?);
        spec["name"] = json!(format!("play_{}", &token()?[..12]));
        if HOST {
            cmd.arg("--network=host");
            spec["host"] = json!("127.0.0.1");
            spec["port"] = json!(self.api.port);
        } else {
            cmd.args(["--network", &self.name]);
            spec["host"] = json!("play");
            spec["port"] = json!(8443);
        }
        let mut input = tempfile()?;
        serde_json::to_writer(&mut input, &spec)?;
        input.rewind()?;
        cmd.args([build::IMAGE, "/edge-player"]).stdin(input);
        let run = |cmd: &mut Command| -> Result<()> {
            let reply = success(cmd, 45).context("Separate Rust player failed")?;
            ensure!(
                reply.stdout.trim_ascii() == b"verified",
                "Missing isolated client confirmation"
            );
            Ok(())
        };
        if HOST {
            return run(&mut cmd);
        }
        docker(&["network", "create", "--internal", &self.name])?;
        let result = docker(&[
            "network", "connect", "--alias", "play", &self.name, &self.name,
        ])
        .and_then(|_| {
            let result = run(&mut cmd);
            let cleanup = docker(&["network", "disconnect", &self.name, &self.name]);
            result?;
            cleanup?;
            Ok(())
        });
        let cleanup = docker(&["network", "rm", &self.name]);
        result?;
        cleanup?;
        Ok(())
    }
}
