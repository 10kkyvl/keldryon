//! Keep the exposed RPC namespaces explicit even when new contracts are added.
use anyhow::{Context, Result, bail, ensure};
use std::{
    net::Ipv4Addr,
    path::{Component, Path},
};

const PLAYER: &[&str] = &[
    "arena",
    "auth",
    "chat",
    "friend",
    "group",
    "inventory",
    "leaderboard",
    "lobby",
    "match",
    "notification",
    "object",
    "party",
    "profile",
    "queue",
    "season",
    "spectator",
    "team",
    "tournament",
    "wallet",
];

pub(crate) fn render(root: &Path, args: &[String]) -> Result<String> {
    let mut port = 7350u16;
    let mut listen = 8443u16;
    let mut bind = Ipv4Addr::LOCALHOST;
    let mut certs = "/run/keldryon";
    let mut backend = "127.0.0.1";
    let mut standalone = false;
    let mut args = args.iter();
    while let Some(option) = args.next() {
        if option == "--standalone" {
            standalone = true;
            continue;
        }
        let (name, value) = match option.split_once('=') {
            Some(p) => p,
            None => (
                option.as_str(),
                args.next()
                    .context("Missing gateway option value")?
                    .as_str(),
            ),
        };
        match name {
            "--bind" => bind = value.parse()?,
            "--port" => port = value.parse()?,
            "--listen" => listen = value.parse()?,
            "--certs" => certs = value,
            "--backend" => backend = value,
            _ => bail!("Unknown gateway option"),
        }
    }
    ensure!(port > 0 && listen > 0, "Expected TCP ports");
    ensure!(
        matches!(backend, "127.0.0.1" | "host.docker.internal"),
        "Expected a local upstream"
    );
    ensure!(
        certs.len() > 1
            && certs.starts_with('/')
            && certs
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_./-".contains(&c))
            && !Path::new(certs)
                .components()
                .any(|c| c == Component::ParentDir),
        "Expected an absolute certificate directory without spaces"
    );
    let mut routes = vec!["GET:/arena".to_owned()];
    if !standalone {
        routes
            .extend(["POST:/v1/guest", "GET:/v1/ws", "GET:/v2/ws", "GET:/lobby"].map(String::from));
        let re = regex::Regex::new(r"^[a-z][a-z0-9_]*[.][a-z][a-z0-9_]*$")?;
        for op in crate::game::schema(root)?.keys() {
            ensure!(re.is_match(op), "Invalid operation name");
            if PLAYER.contains(&op.split_once('.').context("Invalid namespace")?.0) {
                routes.push(format!("POST:/v1/rpc/{op}"));
            }
        }
    }
    let allowed = routes
        .iter()
        .map(|route| format!("        ~^{}$ 1;", route.replace('.', r"\.")))
        .collect::<Vec<_>>()
        .join("\n");
    Ok(format!(
        r#"worker_processes 1;
pid /run/keldryon-nginx-{listen}.pid;
error_log /dev/null;
events {{ worker_connections 512; }}
http {{
    access_log off;
    server_tokens off;
    map "$request_method:$request_uri" $play {{
        default 0;
{allowed}
    }}
    map $http_upgrade $client_connection {{
        default close;
        websocket upgrade;
    }}
    map $http_upgrade $upgrade {{
        default "";
        websocket websocket;
    }}
    limit_conn_zone $binary_remote_addr zone=peers:1m;
    limit_req_zone $binary_remote_addr zone=requests:1m rate=60r/s;
    server {{
        listen {bind}:{listen} ssl;
        ssl_certificate {certs}/fullchain.pem;
        ssl_certificate_key {certs}/privkey.pem;
        ssl_protocols TLSv1.2 TLSv1.3;
        ssl_session_tickets off;
        client_max_body_size 16k;
        client_header_timeout 5s;
        client_body_timeout 5s;
        send_timeout 5s;
        limit_conn peers 32;
        limit_req zone=requests burst=32 nodelay;
        limit_req_status 429;
        if ($play = 0) {{ return 404; }}
        location / {{
            proxy_pass http://{backend}:{port};
            proxy_http_version 1.1;
            proxy_set_header Host localhost;
            proxy_set_header X-Forwarded-For $remote_addr;
            proxy_set_header Forwarded "";
            proxy_set_header X-Real-IP "";
            proxy_set_header Upgrade $upgrade;
            proxy_set_header Connection $client_connection;
            proxy_connect_timeout 2s;
            proxy_send_timeout 5s;
            proxy_read_timeout 70s;
            proxy_next_upstream off;
            proxy_redirect off;
            proxy_buffering off;
        }}
    }}
}}
"#
    ))
}
pub fn run(root: &Path, args: &[String]) -> Result<()> {
    print!("{}", render(root, args)?);
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn closed_routes() -> Result<()> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let conf = render(root, &[])?;
        assert!(conf.contains(r"~^POST:/v1/rpc/auth\.register$ 1;"));
        for hidden in ["/rpc/admin", "/rpc/server", "/console", "/metrics"] {
            assert!(!conf.contains(hidden));
        }
        let solo = render(root, &["--standalone".into()])?;
        assert!(solo.contains("GET:/arena$ 1;") && !solo.contains("/v1/"));
        for (k, v) in [
            ("--port", "0"),
            ("--listen", "65536"),
            ("--backend", "example.invalid"),
            ("--certs", "/x/../y"),
            ("--certs", "/x;"),
            ("--bind", "localhost"),
        ] {
            assert!(render(root, &[k.into(), v.into()]).is_err());
        }
        Ok(())
    }
}
