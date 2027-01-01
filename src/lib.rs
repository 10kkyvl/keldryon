#![forbid(unsafe_code)]
mod admission;
mod api;
mod arena;
mod console;
mod demo;
mod metrics;
mod rooms;
pub mod rules;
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
    let doctor = matches!(args.as_slice(), [cmd] if cmd == "doctor");
    if !doctor && !args.is_empty() {
        let cycles = match args.as_slice() {
            [cmd] if cmd == "demo" => 1,
            [cmd, n] if cmd == "demo" => n
                .to_str()
                .and_then(|s| s.parse::<usize>().ok())
                .filter(|n| (1..=100).contains(n))
                .ok_or("expected 1..100 cycles")?,
            _ => return Err("usage: keldryon [demo [1..100] | migrate | arena | doctor]"),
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
    let limits = match setting("KELDRYON_RATE_LIMITS", "0").as_str() {
        "0" if env::var_os("KELDRYON_TRUSTED_PROXY").is_none() => None,
        "0" => return Err("KELDRYON_TRUSTED_PROXY requires KELDRYON_RATE_LIMITS=1"),
        "1" => {
            let proxy = env::var_os("KELDRYON_TRUSTED_PROXY")
                .map(|value| {
                    value
                        .to_str()
                        .and_then(|s| s.parse::<IpAddr>().ok())
                        .filter(|ip| !ip.is_unspecified() && !ip.is_multicast())
                        .ok_or("KELDRYON_TRUSTED_PROXY must be a single proxy IP")
                })
                .transpose()?;
            Some(std::sync::Arc::new(admission::Limits::new(proxy)))
        }
        _ => return Err("KELDRYON_RATE_LIMITS must be 0 or 1"),
    };
    match setting("KELDRYON_METRICS", "0").as_str() {
        "0" => {}
        "1" if env::var_os("KELDRYON_DATABASE_URL").is_some()
            && env::var_os("KELDRYON_ADMIN_TOKEN").is_some() =>
        {
            metrics::enable()
        }
        "1" => return Err("KELDRYON_METRICS requires a database and administrator credential"),
        _ => return Err("KELDRYON_METRICS must be 0 or 1"),
    }
    let arena_resume = match setting("KELDRYON_ARENA_RESUME", "0").as_str() {
        "0" => None,
        "1" => Some(false),
        "fixed" => Some(true),
        _ => return Err("KELDRYON_ARENA_RESUME must be 0, 1 or fixed"),
    };
    if arena_resume.is_some() && env::var_os("KELDRYON_DATABASE_URL").is_none() {
        return Err("KELDRYON_ARENA_RESUME requires a database");
    }
    // A failed bind must not fence an existing worker with the same name.
    let listener = TcpListener::bind(addr).await.map_err(|e| match e.kind() {
        std::io::ErrorKind::AddrInUse if doctor => "port busy, try KELDRYON_PORT=0 keldryon doctor",
        _ => "bind failed, check host and port",
    })?;
    let port = listener
        .local_addr()
        .map_err(|_| "local port unavailable")?
        .port();
    let stop = shutdown_signal()?;
    let admin = env::var_os("KELDRYON_ADMIN_TOKEN").map(|_| setting("KELDRYON_ADMIN_TOKEN", ""));
    let api = if env::var_os("KELDRYON_DATABASE_URL").is_some() {
        if doctor {
            let pg = api::diagnose(&database()?, admin.as_deref()).await?;
            println!(
                "{}",
                serde_json::json!({"event":"doctor","mode":"accounts","version":env!("CARGO_PKG_VERSION"),"postgres":pg,"next":"keldryon"})
            );
            return Ok(());
        }
        let mut api = api::setup(&database()?, false, admin.as_deref()).await?;
        api.arena_resume = arena_resume;
        Some(api)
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
    if doctor {
        println!(
            "{}",
            serde_json::json!({"event":"doctor","mode":"guest","version":env!("CARGO_PKG_VERSION"),"next":"keldryon demo"})
        );
        return Ok(());
    }
    println!(r#"{{"event":"ready","port":{port}}}"#);
    server::serve(
        listener,
        stop,
        tokio::sync::watch::channel(0).0,
        api,
        limits,
    )
    .await?;
    println!(r#"{{"event":"stopped"}}"#);
    Ok(())
}

/// Run the server CLI with the built-in two-team relay game.
pub fn run_default() -> ExitCode {
    run_with::<rules::Relay>()
}

/// Use a trusted Rust game compiled into this server for the team RPCs.
/// Call directly from a synchronous `main`. The same executable handles
/// private rule invocations, so avoid side effects before this call.
pub fn run_with<G: rules::Game>() -> ExitCode {
    if let Some(exit) = rules::initialize::<G>() {
        return exit;
    }
    serve()
}

#[tokio::main(flavor = "current_thread")]
async fn serve() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(reason) => {
            eprintln!(r#"{{"event":"error","reason":"{reason}"}}"#);
            ExitCode::FAILURE
        }
    }
}
