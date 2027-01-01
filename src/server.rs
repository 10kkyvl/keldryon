use crate::admission::{self, Kind, Limits};
use crate::rooms::{Claim, Client, Hub, SESSION_TTL};
use futures_util::{SinkExt, StreamExt};
use http_body_util::Full;
use hyper::{
    Request, Response, StatusCode,
    body::{Bytes, Incoming},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::TokioIo;
use std::{convert::Infallible, future::poll_fn, sync::OnceLock, task::Poll, time::Duration};
use std::{net::IpAddr, sync::Arc};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::{TcpListener, TcpStream},
    sync::watch,
    task::JoinSet,
    time::{Instant, interval, sleep, sleep_until, timeout},
};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{
        Error, Message,
        handshake::server::create_response_with_body,
        protocol::{CloseFrame, Role, WebSocketConfig, frame::coding::CloseCode},
    },
};

const MAX_CONNECTIONS: usize = 128;
const HTTP_TIMEOUT: Duration = Duration::from_secs(5);
pub(crate) const IDLE: Duration = Duration::from_secs(60);
const WRITE: Duration = Duration::from_secs(2);
const MAX_FRAME: usize = 4096;
pub(crate) type Reply = Response<Full<Bytes>>;

pub(crate) fn response(status: StatusCode, body: impl Into<Bytes>) -> Reply {
    let mut response = Response::new(Full::new(body.into()));
    *response.status_mut() = status;
    response.headers_mut().insert(
        "x-content-type-options",
        hyper::header::HeaderValue::from_static("nosniff"),
    );
    response.headers_mut().insert(
        "cache-control",
        hyper::header::HeaderValue::from_static("no-store"),
    );
    response
}

enum Upgrade {
    Fresh { expires_at: Instant, v2: bool },
    Resume(Claim),
    Arena(Box<crate::api::arena_resume::Seat>),
    Lobby(Box<crate::api::lobby_room::Access>),
}

fn route(req: Request<Incoming>, hub: &Hub, upgrade: &OnceLock<Upgrade>) -> Reply {
    match (
        req.method().as_str(),
        req.uri().path_and_query().map(|x| x.as_str()),
    ) {
        ("GET", Some(path))
            if path.starts_with("/console/") && crate::console::local_request(req.headers()) =>
        {
            crate::console::serve(path)
        }
        ("GET", Some("/healthz")) => response(StatusCode::OK, "ok\n"),
        ("POST", Some("/v1/guest")) => match hub.state().issue(Instant::now()) {
            Ok(token) => response(StatusCode::CREATED, token),
            Err("ticket_limit") => response(StatusCode::TOO_MANY_REQUESTS, "ticket_limit"),
            Err(_) => response(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        },
        ("GET", Some(path @ ("/v1/ws" | "/v2/ws"))) => {
            let v2 = path == "/v2/ws";
            let Ok(reply) = create_response_with_body(&req, Full::default) else {
                return response(StatusCode::BAD_REQUEST, "bad_upgrade");
            };
            let mut auth = req.headers().get_all("authorization").iter();
            let value = auth
                .next()
                .and_then(|h| h.to_str().ok())
                .unwrap_or_default();
            if auth.next().is_some() {
                return response(StatusCode::UNAUTHORIZED, "invalid_ticket");
            }
            let admission = if let Some(proof) = value.strip_prefix("Resume ").filter(|_| v2) {
                let mut headers = req.headers().get_all("x-keldryon-after").iter();
                let after = headers
                    .next()
                    .and_then(|h| h.to_str().ok())
                    .filter(|s| s.bytes().all(|ch| ch.is_ascii_digit()))
                    .and_then(|s| s.parse().ok());
                let Some(after) = after.filter(|_| headers.next().is_none()) else {
                    return response(StatusCode::BAD_REQUEST, "invalid_cursor");
                };
                match hub.claim(proof, after) {
                    Ok(claim) => Upgrade::Resume(claim),
                    Err("invalid_cursor") => {
                        return response(StatusCode::BAD_REQUEST, "invalid_cursor");
                    }
                    Err("still_connected") => {
                        return response(StatusCode::CONFLICT, "still_connected");
                    }
                    Err("unavailable") => {
                        return response(StatusCode::SERVICE_UNAVAILABLE, "unavailable");
                    }
                    Err(_) => return response(StatusCode::UNAUTHORIZED, "invalid_resume"),
                }
            } else {
                let mut state = hub.state();
                let now = Instant::now();
                if !value
                    .strip_prefix("Bearer ")
                    .is_some_and(|s| state.redeem(s, now))
                {
                    return response(StatusCode::UNAUTHORIZED, "invalid_ticket");
                }
                Upgrade::Fresh {
                    expires_at: now + SESSION_TTL,
                    v2,
                }
            };
            upgrade.get_or_init(|| admission);
            reply
        }
        _ => response(StatusCode::NOT_FOUND, "not_found"),
    }
}

async fn handle(
    stream: TcpStream,
    hub: Hub,
    api: Option<crate::api::Api>,
    source: Option<(IpAddr, Arc<Limits>)>,
) {
    // The permit outlives HTTP, including an upgraded socket and a cancelled write.
    let permit = OnceLock::new();
    let upgrade = OnceLock::new();
    let service = service_fn(|req: Request<Incoming>| async {
        if let Some((ip, limits)) = &source {
            let path = req.uri().path();
            let rpc = path.strip_prefix("/v1/rpc/");
            let class = match (req.method().as_str(), rpc) {
                ("POST", Some(op)) if admission::login(op) => Some(Kind::Login),
                ("POST", Some(_)) => Some(Kind::Rpc),
                ("POST", _) if path == "/v1/guest" => Some(Kind::Guest),
                ("GET", _) if path == "/arena" => Some(Kind::Rpc),
                ("GET", _) if matches!(path, "/v1/ws" | "/v2/ws" | "/lobby") => Some(Kind::Guest),
                _ => None,
            };
            if let Some(kind) = class {
                match limits.admit(*ip, req.headers(), kind) {
                    Ok(lease) => {
                        permit.get_or_init(|| lease);
                    }
                    Err(denied) => {
                        if matches!(denied, admission::Denied::Limited) {
                            crate::metrics::RATE_LIMITED.bump();
                        }
                        return Ok(denied.reply(rpc.is_some()));
                    }
                }
            }
        }
        let reply = match (req.method().as_str(), req.uri().path()) {
            ("POST", path) if path.starts_with("/v1/rpc/") => {
                crate::api::rpc(api.as_ref(), req, source.is_some()).await
            }
            ("GET", "/lobby") if req.uri().query().is_none() => {
                let Ok(reply) = create_response_with_body(&req, Full::default) else {
                    return Ok(response(StatusCode::BAD_REQUEST, "bad_upgrade"));
                };
                match crate::api::lobby_room::authorize(
                    api.as_ref(),
                    req.headers(),
                    source.is_some(),
                )
                .await
                {
                    Ok(access) => {
                        upgrade.get_or_init(|| Upgrade::Lobby(Box::new(access)));
                        reply
                    }
                    Err(reply) => reply,
                }
            }
            ("GET", "/arena") if req.uri().query().is_none() => {
                let Some(api) = api.as_ref().filter(|a| a.arena_resume.is_some()) else {
                    return Ok(response(StatusCode::NOT_FOUND, "not_found"));
                };
                let Ok(reply) = create_response_with_body(&req, Full::default) else {
                    return Ok(response(StatusCode::BAD_REQUEST, "bad_upgrade"));
                };
                match crate::api::arena_resume::join(api, req.headers(), source.is_some()).await {
                    Ok(seat) => {
                        upgrade.get_or_init(|| Upgrade::Arena(Box::new(seat)));
                        reply
                    }
                    Err(reply) => reply,
                }
            }
            ("GET", "/metrics") if req.uri().query().is_none() && crate::metrics::enabled() => {
                crate::api::metrics(api.as_ref(), req.headers(), &hub).await
            }
            ("GET", "/readyz") if req.uri().query().is_none() => {
                crate::api::ready(api.as_ref()).await
            }
            _ => route(req, &hub, &upgrade),
        };
        Ok::<_, Infallible>(reply)
    });
    let http = http1::Builder::new()
        .keep_alive(false)
        .max_buf_size(16384)
        .serve_connection(TokioIo::new(stream), service)
        .without_shutdown();
    let Ok(Ok(parts)) = timeout(HTTP_TIMEOUT, http).await else {
        return;
    };
    let (io, read_buf) = (parts.io, parts.read_buf);
    let Some(upgrade) = upgrade.into_inner() else {
        return;
    };
    let config = WebSocketConfig::default()
        .read_buffer_size(8192)
        .write_buffer_size(0)
        .max_write_buffer_size(16384)
        .max_frame_size(Some(MAX_FRAME))
        .max_message_size(Some(MAX_FRAME));
    // A first frame can arrive in the same read as the upgrade headers.
    let ws = WebSocketStream::from_partially_read(
        io.into_inner(),
        read_buf.to_vec(),
        Role::Server,
        Some(config),
    )
    .await;
    let admission = match upgrade {
        Upgrade::Fresh { expires_at, v2 } => {
            let client = if v2 {
                hub.open(expires_at, true)
            } else {
                hub.connect(expires_at)
            };
            client.map(|client| (client, expires_at))
        }
        Upgrade::Resume(claim) => claim.finish(),
        Upgrade::Arena(seat) => return seat.play(ws).await,
        Upgrade::Lobby(access) => return access.run(ws).await,
    };
    let Ok((client, expires_at)) = admission else {
        return;
    };
    session(ws, client, expires_at).await;
}

// Never follow an interrupted write with a close: flushing could send buffered data.
pub(crate) async fn write_until(
    expires_at: Instant,
    write: impl Future<Output = Result<(), Error>>,
) -> bool {
    let deadline = expires_at.min(Instant::now() + WRITE);
    let timer = sleep_until(deadline);
    tokio::pin!(timer, write);
    poll_fn(|cx| {
        // A writable socket can wake us after the deadline but before the next timer tick.
        if Instant::now() >= deadline || timer.as_mut().poll(cx).is_ready() {
            return Poll::Ready(false);
        }
        write.as_mut().poll(cx).map(|result| result.is_ok())
    })
    .await
}

async fn session<S: AsyncRead + AsyncWrite + Unpin>(
    mut ws: WebSocketStream<S>,
    mut client: Client,
    expires_at: Instant,
) {
    let expiry = sleep_until(expires_at);
    let idle = sleep(IDLE);
    tokio::pin!(expiry, idle);
    let mut overflow = false;
    while Instant::now() < expires_at {
        let outgoing = tokio::select! {
            biased;
            _ = &mut expiry => break,
            closed = &mut client.closed => {
                overflow = closed.is_ok();
                break;
            }
            _ = &mut idle => break,
            item = client.rx.recv() => {
                if !write_until(expires_at, ws.send(item.message)).await {
                    return;
                }
                continue;
            }
            input = ws.next() => {
                if Instant::now() >= expires_at {
                    break;
                }
                idle.as_mut().reset(Instant::now() + IDLE);
                match input {
                    Some(Ok(Message::Text(text))) => {
                        client.receive(&text);
                        continue
                    },
                    Some(Ok(Message::Ping(_) | Message::Close(_))) => {
                        if !write_until(expires_at, ws.flush()).await {
                            return
                        }
                        if matches!(input, Some(Ok(Message::Close(_)))) {
                            return
                        }
                        continue
                    }
                    Some(Ok(Message::Pong(_))) => continue,
                    Some(Ok(Message::Binary(_))) => Message::Close(Some(CloseFrame {
                        code: CloseCode::Unsupported, reason: "text_only".into()
                    })),
                    Some(Err(Error::Capacity(_))) => Message::Close(Some(CloseFrame {
                        code: CloseCode::Size, reason: "too_large".into()
                    })),
                    _ => return
                }
            }
        };
        let _ = write_until(expires_at, ws.send(outgoing)).await;
        return;
    }
    drop(client);
    let expired = Instant::now() >= expires_at;
    if expired || overflow {
        let close = CloseFrame {
            code: CloseCode::Library(if expired { 4001 } else { 4002 }),
            reason: if expired {
                "session_expired"
            } else {
                "queue_full"
            }
            .into(),
        };
        // Membership is already gone even if this best-effort close times out.
        let _ = timeout(WRITE, ws.close(Some(close))).await;
    }
}

pub async fn serve(
    listener: TcpListener,
    stop: impl Future<Output = ()>,
    count: watch::Sender<usize>,
    api: Option<crate::api::Api>,
    limits: Option<Arc<Limits>>,
) -> Result<(), &'static str> {
    serve_bounded(listener, stop, count, api, limits, MAX_CONNECTIONS).await
}

async fn serve_bounded(
    listener: TcpListener,
    stop: impl Future<Output = ()>,
    count: watch::Sender<usize>,
    api: Option<crate::api::Api>,
    limits: Option<Arc<Limits>>,
    limit: usize,
) -> Result<(), &'static str> {
    let (cancel, _) = watch::channel(());
    let hub = Hub::default();
    let mut sweep = interval(Duration::from_secs(1));
    sweep.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    // Keep the registry refresh independent of accepts and in the listener's lifetime.
    let registry = api.clone();
    let heartbeat = async move {
        if let Some(instance) = registry.as_ref().filter(|instance| instance.clustered()) {
            let mut tick = interval(Duration::from_millis(500));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tick.tick().await;
                if !instance.heartbeat().await {
                    // Retry transient contention inside the TTL. PostgreSQL refuses
                    // any renewal after expiry or replacement, as reflected by readyz.
                    tick.reset_after(Duration::from_millis(400));
                }
            }
        }
        std::future::pending::<()>().await;
    };
    let cleanup_api = api.clone();
    let cleanup = async move {
        if let Some(instance) = cleanup_api {
            instance.sweep_dispatches().await;
        }
        std::future::pending::<()>().await;
    };
    tokio::pin!(heartbeat, cleanup);
    let mut tasks = JoinSet::new();
    tokio::pin!(stop);
    let result = loop {
        if tasks.is_empty() && !hub.state().only_reservations() {
            break Err("stale room");
        }
        count.send_replace(tasks.len());
        tokio::select! {
            biased;
            _ = &mut stop => break Ok(()),
            _ = &mut cleanup => break Err("dispatch cleanup stopped"),
            _ = &mut heartbeat => break Err("node registry stopped"),
            Some(result) = tasks.join_next(), if !tasks.is_empty() => {
                if result.is_err() { break Err("connection task failed") }
            }
            _ = sweep.tick() => {
                let now = Instant::now();
                hub.state().sweep(now);
                if let Some(limits) = &limits { limits.sweep(now); }
            },
            socket = listener.accept() => {
                let Ok((stream, address)) = socket else { break Err("accept failed") };
                if tasks.len() >= limit { crate::metrics::REFUSED.bump(); continue; }
                let source = limits.as_ref().map(|lim| (address.ip(), lim.clone()));
                let mut stopping = cancel.subscribe();
                let hub = hub.clone();
                let api = api.clone();
                tasks.spawn(async move {
                    let _connection=crate::metrics::Connection::start();
                    tokio::select! {
                        _ = stopping.changed() => {},
                        _ = handle(stream, hub, api, source) => {}
                    }
                });
            }
        }
    };
    drop(listener);
    drop(cancel);
    let drain = async {
        while let Some(outcome) = tasks.join_next().await {
            outcome.map_err(|_| "connection task failed")?;
        }
        hub.state().release_reservations();
        if !hub.state().empty() {
            return Err("incomplete cleanup");
        }
        if let Some(api) = api {
            api.relinquish().await;
        }
        result
    };
    match timeout(Duration::from_secs(3), drain).await {
        Ok(r) => r,
        Err(_) => {
            tasks.shutdown().await;
            Err("shutdown deadline exceeded")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        sync::oneshot,
    };

    #[tokio::test(start_paused = true)]
    async fn cancelled_write_keeps_room_bytes_until_socket_teardown() {
        let hub = Hub::default();
        let expires = Instant::now() + SESSION_TTL;
        let client = hub.connect(expires).unwrap();
        client.rx.try_recv().unwrap();
        client.receive(r#"{"op":"create"}"#);
        let budget = client.room_budget();
        let remaining = budget.available_permits();
        assert!(remaining < 96 * 1024);
        let (io, mut reader) = tokio::io::duplex(1);
        let ws = WebSocketStream::from_raw_socket(io, Role::Server, None).await;
        let mut session = Box::pin(session(ws, client, expires));
        tokio::select! {
            _ = &mut session => panic!("write was not blocked"),
            byte = reader.read_u8() => assert_eq!(byte.unwrap(),0x81),
        }
        assert_eq!(budget.available_permits(), remaining);
        drop(session);
        assert_eq!(budget.available_permits(), 96 * 1024);
        assert!(hub.state().empty());
    }

    #[tokio::test(start_paused = true)]
    async fn queue_full_is_distinct_from_session_expiry_and_revokes_resume() {
        let hub = Hub::default();
        let expires = Instant::now() + SESSION_TTL;
        let client = hub.open(expires, true).unwrap();
        client.rx.try_recv().unwrap();
        client.receive(r#"{"op":"create"}"#);
        let joined = client.rx.try_recv().unwrap();
        let event: serde_json::Value =
            serde_json::from_str(joined.message.to_text().unwrap()).unwrap();
        drop(joined);
        for _ in 0..17 {
            client.receive("{}");
        }
        assert!(hub.state().empty());
        assert_eq!(
            hub.claim(event["resume"].as_str().unwrap(), 0).err(),
            Some("invalid_resume")
        );
        let (io, reader) = tokio::io::duplex(128);
        let ws = WebSocketStream::from_raw_socket(io, Role::Server, None).await;
        let mut peer = WebSocketStream::from_raw_socket(reader, Role::Client, None).await;
        session(ws, client, expires).await;
        let Some(Ok(Message::Close(Some(close)))) = peer.next().await else {
            panic!("missing queue close")
        };
        assert_eq!(u16::from(close.code), 4002);
        assert_eq!(close.reason, "queue_full");
    }

    #[tokio::test(start_paused = true)]
    async fn session_expiry_interrupts_a_stalled_write() {
        let hub = Hub::default();
        let expires_at = Instant::now() + Duration::from_millis(100);
        let client = hub.connect(expires_at).unwrap();
        client.receive(r#"{"op":"create"}"#);
        let (io, mut reader) = tokio::io::duplex(1);
        let ws = WebSocketStream::from_raw_socket(io, Role::Server, None).await;
        // The first byte fills the pipe. No reader frees capacity until the task ends.
        session(ws, client, expires_at).await;
        assert_eq!(Instant::now(), expires_at);
        assert!(hub.state().empty());
        let mut bytes = Vec::new();
        assert_eq!(reader.read_to_end(&mut bytes).await.unwrap(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn session_expiry_precedes_a_write_resuming_between_timer_ticks() {
        let hub = Hub::default();
        let remaining = Duration::from_micros(500);
        let expires_at = Instant::now() + remaining;
        let client = hub.connect(expires_at).unwrap();
        let (io, mut reader) = tokio::io::duplex(1);
        let ws = WebSocketStream::from_raw_socket(io, Role::Server, None).await;
        let ((), sent) = tokio::join!(
            biased;
            session(ws, client, expires_at),
            async {
                tokio::time::advance(remaining).await;
                let mut bytes = Vec::new();
                reader.read_to_end(&mut bytes).await.unwrap()
            }
        );
        assert_eq!(sent, 1);
        assert!(hub.state().empty());
    }

    #[tokio::test(start_paused = true)]
    async fn session_expiry_drops_queue_and_membership_before_close() {
        let hub = Hub::default();
        let expires_at = Instant::now() + SESSION_TTL;
        let client = hub.connect(expires_at).unwrap();
        client.receive(r#"{"op":"create"}"#);
        let (io, reader) = tokio::io::duplex(1);
        let ws = WebSocketStream::from_raw_socket(io, Role::Server, None).await;
        let mut peer = WebSocketStream::from_raw_socket(reader, Role::Client, None).await;
        tokio::time::advance(SESSION_TTL).await;
        tokio::join!(
            biased;
            session(ws, client, expires_at),
            async {
                // The close frame is blocked until we read. No queued hello may precede it.
                assert!(hub.state().empty());
                let Some(Ok(Message::Close(Some(close)))) = peer.next().await else {
                    panic!("expected expiry before queued events");
                };
                assert_eq!(u16::from(close.code), 4001);
            }
        );
    }

    #[tokio::test(start_paused = true)]
    async fn session_expiry_after_active_upgrade() {
        use tokio::time::advance;
        use tokio_tungstenite::{client_async, tungstenite::client::IntoClientRequest};

        let hub = Hub::default();
        let token = hub.state().issue(Instant::now()).unwrap();
        advance(Duration::from_secs(29)).await;
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = async {
            let (stream, _) = listener.accept().await.unwrap();
            handle(stream, hub.clone(), None, None).await;
        };
        let player = async {
            let mut request = format!("ws://{addr}/v1/ws").into_client_request().unwrap();
            request
                .headers_mut()
                .insert("authorization", format!("Bearer {token}").parse().unwrap());
            let stream = TcpStream::connect(addr).await.unwrap();
            let (mut ws, _) = client_async(request, stream).await.unwrap();
            assert!(matches!(ws.next().await, Some(Ok(Message::Text(_)))));
            ws.send(Message::text(r#"{"op":"create"}"#)).await.unwrap();
            assert!(matches!(ws.next().await, Some(Ok(Message::Text(_)))));
            for _ in 0..19 {
                advance(Duration::from_secs(45)).await;
                ws.send(Message::Ping(Bytes::new())).await.unwrap();
                assert!(matches!(ws.next().await, Some(Ok(Message::Pong(_)))));
            }
            advance(Duration::from_millis(44_999)).await;
            ws.send(Message::Ping(Bytes::new())).await.unwrap();
            assert!(matches!(ws.next().await, Some(Ok(Message::Pong(_)))));
            advance(Duration::from_millis(1)).await;
            let Some(Ok(Message::Close(Some(close)))) = ws.next().await else {
                panic!("expected session expiry");
            };
            assert_eq!(u16::from(close.code), 4001);
            assert_eq!(close.reason, "session_expired");
            assert!(hub.state().empty());
        };
        // Keep Tokio from auto-advancing the paused clock while TCP is pending.
        let start = std::time::Instant::now();
        tokio::select! {
            _ = async { tokio::join!(server, player); } => {}
            _ = async {
                while start.elapsed() < Duration::from_secs(4) {
                    tokio::task::yield_now().await;
                }
            } => panic!("loopback deadline exceeded"),
        }
    }

    #[tokio::test]
    async fn connection_limit_and_recovery() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (stop, stopped) = oneshot::channel::<()>();
        let (count, mut rx) = watch::channel(0);
        let server = serve_bounded(
            listener,
            async {
                let _ = stopped.await;
            },
            count,
            None,
            None,
            1,
        );
        let clients = async {
            let held = TcpStream::connect(addr).await.unwrap();
            rx.wait_for(|n| *n == 1).await.unwrap();
            let mut extra = TcpStream::connect(addr).await.unwrap();
            assert!(matches!(extra.read(&mut [0; 1]).await, Ok(0) | Err(_)));
            drop(held);
            rx.wait_for(|n| *n == 0).await.unwrap();
            let mut probe = TcpStream::connect(addr).await.unwrap();
            probe
                .write_all(b"GET /healthz HTTP/1.1\r\nHost: localhost\r\n\r\n")
                .await
                .unwrap();
            let mut response = String::new();
            probe.read_to_string(&mut response).await.unwrap();
            assert!(response.starts_with("HTTP/1.1 200 "));
            drop(stop);
        };
        timeout(Duration::from_secs(4), async {
            let (result, ()) = tokio::join!(server, clients);
            result.unwrap();
        })
        .await
        .unwrap();
    }
}
