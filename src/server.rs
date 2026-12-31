use crate::rooms::{Client, Hub, SESSION_TTL};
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
const IDLE: Duration = Duration::from_secs(60);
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

fn route(req: Request<Incoming>, hub: &Hub, upgrade: &OnceLock<Instant>) -> Reply {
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
        ("GET", Some("/v1/ws")) => {
            let Ok(reply) = create_response_with_body(&req, Full::default) else {
                return response(StatusCode::BAD_REQUEST, "bad_upgrade");
            };
            let token = req
                .headers()
                .get("authorization")
                .and_then(|h| h.to_str().ok())
                .and_then(|h| h.strip_prefix("Bearer "));
            let mut state = hub.state();
            let now = Instant::now();
            if !token.is_some_and(|s| state.redeem(s, now)) {
                return response(StatusCode::UNAUTHORIZED, "invalid_ticket");
            }
            upgrade.get_or_init(|| now + SESSION_TTL);
            reply
        }
        _ => response(StatusCode::NOT_FOUND, "not_found"),
    }
}

async fn handle(stream: TcpStream, hub: Hub, api: Option<crate::api::Api>) {
    let upgrade = OnceLock::new();
    let service = service_fn(|req: Request<Incoming>| async {
        let reply = match (req.method().as_str(), req.uri().path()) {
            ("POST", path) if path.starts_with("/v1/rpc/") => {
                crate::api::rpc(api.as_ref(), req).await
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
    let Some(&expires_at) = upgrade.get() else {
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
        parts.io.into_inner(),
        parts.read_buf.to_vec(),
        Role::Server,
        Some(config),
    )
    .await;
    let Ok(client) = hub.connect(expires_at) else {
        return;
    };
    session(ws, client, expires_at).await;
}

// Never follow an interrupted write with a close: flushing could send buffered data.
async fn write_until(expires_at: Instant, write: impl Future<Output = Result<(), Error>>) -> bool {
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
    while Instant::now() < expires_at {
        let outgoing = tokio::select! {
            biased;
            _ = &mut expiry => break,
            _ = &mut client.closed => break,
            _ = &mut idle => break,
            Some(message) = client.rx.recv() => message,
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
        if Instant::now() >= expires_at {
            break;
        }
        let closing = outgoing.is_close();
        if !write_until(expires_at, ws.send(outgoing)).await || closing {
            return;
        }
    }
    drop(client);
    if Instant::now() >= expires_at {
        let close = CloseFrame {
            code: CloseCode::Library(4001),
            reason: "session_expired".into(),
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
) -> Result<(), &'static str> {
    serve_bounded(listener, stop, count, api, MAX_CONNECTIONS).await
}

async fn serve_bounded(
    listener: TcpListener,
    stop: impl Future<Output = ()>,
    count: watch::Sender<usize>,
    api: Option<crate::api::Api>,
    limit: usize,
) -> Result<(), &'static str> {
    let (cancel, _) = watch::channel(());
    let hub = Hub::default();
    let mut sweep = interval(Duration::from_secs(1));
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
        if tasks.is_empty() && !hub.state().empty() {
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
            _ = sweep.tick() => hub.state().expire_tickets(Instant::now()),
            socket = listener.accept() => {
                let Ok((stream, _)) = socket else { break Err("accept failed") };
                if tasks.len() >= limit { continue; }
                let mut stopping = cancel.subscribe();
                let hub = hub.clone();
                let api = api.clone();
                tasks.spawn(async move {
                    tokio::select! {
                        _ = stopping.changed() => {},
                        _ = handle(stream, hub, api) => {}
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
            handle(stream, hub.clone(), None).await;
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
