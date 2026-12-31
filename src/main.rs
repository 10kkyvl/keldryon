#![forbid(unsafe_code)]
mod api;
mod arena;
mod console;
mod demo;
mod rooms;
mod server;

use std::{
    env,
    net::{IpAddr, SocketAddr},
    process::ExitCode,
};
use tokio::net::TcpListener;

fn setting(name: &str, fallback: &str) -> String {
    match env::var(name) {
        Ok(v) => v,
        Err(env::VarError::NotPresent) => fallback.to_owned(),
        Err(_) => String::new(),
    }
}

fn config(host: &str, port: &str) -> Result<SocketAddr, &'static str> {
    let ip: IpAddr = host
        .parse()
        .map_err(|_| "KELDRYON_HOST must be a loopback IP")?;
    if !ip.is_loopback() {
        return Err("KELDRYON_HOST must be a loopback IP");
    }
    let port = port.parse().map_err(|_| "KELDRYON_PORT must be 0..65535")?;
    Ok(SocketAddr::new(ip, port))
}

#[cfg(unix)]
fn shutdown_signal() -> Result<impl Future<Output = ()>, &'static str> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut term = signal(SignalKind::terminate()).map_err(|_| "SIGTERM setup failed")?;
    let mut interrupt = signal(SignalKind::interrupt()).map_err(|_| "SIGINT setup failed")?;
    Ok(async move {
        tokio::select! {
            _ = term.recv() => {},
            _ = interrupt.recv() => {},
        }
    })
}

#[cfg(not(unix))]
fn shutdown_signal() -> Result<impl Future<Output = ()>, &'static str> {
    Ok(async {
        if tokio::signal::ctrl_c().await.is_err() {
            eprintln!(r#"{{"event":"signal_error"}}"#);
        }
    })
}

async fn run() -> Result<(), &'static str> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if matches!(args.as_slice(), [cmd] if cmd == "arena") {
        return arena::run().await;
    }
    let database =
        || env::var("KELDRYON_DATABASE_URL").map_err(|_| "KELDRYON_DATABASE_URL is required");
    if matches!(args.as_slice(), [cmd] if cmd == "migrate") {
        api::setup(&database()?, true, None).await?;
        println!(r#"{{"event":"migrated"}}"#);
        return Ok(());
    }
    if !args.is_empty() {
        let cycles = match args.as_slice() {
            [cmd] if cmd == "demo" => 1,
            [cmd, n] if cmd == "demo" => n
                .to_str()
                .and_then(|s| s.parse::<usize>().ok())
                .filter(|n| (1..=100).contains(n))
                .ok_or("expected 1..100 cycles")?,
            _ => return Err("usage: keldryon [demo [1..100] | migrate | arena]"),
        };
        return demo::run(cycles).await;
    }
    let mut addr = config(
        &setting("KELDRYON_HOST", "127.0.0.1"),
        &setting("KELDRYON_PORT", "7350"),
    )?;
    match setting("KELDRYON_CONTAINER", "0").as_str() {
        "0" => {}
        "1" => addr.set_ip(IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED)),
        _ => return Err("KELDRYON_CONTAINER must be 0 or 1"),
    }
    // A failed bind must not fence an existing worker with the same name.
    let listener = TcpListener::bind(addr)
        .await
        .map_err(|_| "bind failed, check host and port")?;
    let port = listener
        .local_addr()
        .map_err(|_| "local port unavailable")?
        .port();
    let stop = shutdown_signal()?;
    let admin = env::var_os("KELDRYON_ADMIN_TOKEN").map(|_| setting("KELDRYON_ADMIN_TOKEN", ""));
    let api = if env::var_os("KELDRYON_DATABASE_URL").is_some() {
        Some(api::setup(&database()?, false, admin.as_deref()).await?)
    } else if [
        "KELDRYON_NODE_NAME",
        "KELDRYON_NODE_REGION",
        "KELDRYON_NODE_SLOTS",
    ]
    .iter()
    .any(|name| env::var_os(name).is_some())
    {
        return Err("node configuration requires a database");
    } else if admin.is_some() {
        return Err("KELDRYON_ADMIN_TOKEN requires a database");
    } else {
        None
    };
    println!(r#"{{"event":"ready","port":{port}}}"#);
    server::serve(listener, stop, tokio::sync::watch::channel(0).0, api).await?;
    println!(r#"{{"event":"stopped"}}"#);
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(reason) => {
            eprintln!(r#"{{"event":"error","reason":"{reason}"}}"#);
            ExitCode::FAILURE
        }
    }
}
