use crate::server;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    net::SocketAddr,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{oneshot, watch},
    time::timeout,
};
use tokio_tungstenite::{
    WebSocketStream, client_async,
    tungstenite::{Error, Message, client::IntoClientRequest},
};

type Result<T> = std::result::Result<T, &'static str>;
type Socket = WebSocketStream<TcpStream>;

async fn guest(addr: SocketAddr) -> Result<String> {
    let mut http = TcpStream::connect(addr)
        .await
        .map_err(|_| "guest connection failed")?;
    http.write_all(b"POST /v1/guest HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.map_err(|_|"guest request failed")?;
    let mut reply = String::new();
    http.take(4096)
        .read_to_string(&mut reply)
        .await
        .map_err(|_| "guest read failed")?;
    let (headers, token) = reply
        .split_once("\r\n\r\n")
        .ok_or("guest response missing")?;
    if !headers.starts_with("HTTP/1.1 201 ") || token.len() != 32 {
        return Err("guest refused");
    }
    Ok(token.to_owned())
}

async fn open(addr: SocketAddr, token: &str) -> Result<Socket> {
    let mut req = format!("ws://{addr}/v1/ws")
        .into_client_request()
        .map_err(|_| "invalid URL")?;
    req.headers_mut().insert(
        "authorization",
        format!("Bearer {token}")
            .parse()
            .map_err(|_| "invalid header")?,
    );
    let stream = TcpStream::connect(addr)
        .await
        .map_err(|_| "connection failed")?;
    match client_async(req, stream).await {
        Ok((ws, _)) => Ok(ws),
        Err(Error::Http(response)) if response.status() == 401 => Err("invalid_ticket"),
        _ => Err("upgrade failed"),
    }
}

struct Player {
    ws: Socket,
    id: u64,
}
impl Player {
    async fn new(addr: SocketAddr) -> Result<Self> {
        let mut p = Self {
            ws: open(addr, &guest(addr).await?).await?,
            id: 0,
        };
        p.id = p.event("hello").await?["id"]
            .as_u64()
            .ok_or("no player id")?;
        Ok(p)
    }
    async fn event(&mut self, expected: &str) -> Result<Value> {
        let Some(Ok(Message::Text(msg))) = self.ws.next().await else {
            return Err("missing text frame");
        };
        let v: Value = serde_json::from_str(&msg).map_err(|_| "bad event")?;
        if v["event"] != expected {
            return Err("unexpected event");
        }
        Ok(v)
    }
    async fn send(&mut self, cmd: Value) -> Result<()> {
        self.ws
            .send(Message::text(cmd.to_string()))
            .await
            .map_err(|_| "send failed")
    }
    async fn create(&mut self) -> Result<String> {
        self.send(json!({"op":"create"})).await?;
        self.event("joined").await?["room"]
            .as_str()
            .map(str::to_owned)
            .ok_or("missing room")
    }
    async fn say(&mut self, room: &str, text: &str) -> Result<Value> {
        self.send(json!({"op":"say","room":room,"text":text}))
            .await?;
        let expected = json!({"event":"message","room":room,"from":self.id,"text":text});
        if self.event("message").await? != expected {
            return Err("incorrect echo");
        }
        Ok(expected)
    }
}

async fn exchange(addr: SocketAddr) -> Result<Duration> {
    let (mut a, mut b, mut c) =
        tokio::try_join!(Player::new(addr), Player::new(addr), Player::new(addr))?;
    if a.id == b.id || a.id == c.id || b.id == c.id {
        return Err("duplicate guest");
    }
    let room = a.create().await?;
    b.send(json!({"op":"join","room":room})).await?;
    if b.event("joined").await?["room"] != room {
        return Err("joined wrong room");
    }
    let other = c.create().await?;
    if other == room {
        return Err("room collision");
    }
    let start = Instant::now();
    let message = a.say(&room, "hello").await?;
    if b.event("message").await? != message {
        return Err("incorrect delivery");
    }
    let elapsed = start.elapsed();
    // This echo must be next on C's FIFO after A's broadcast was committed.
    c.say(&other, "control").await?;
    a.send(json!({"op":"leave"})).await?;
    a.event("left").await?;
    b.say(&room, "still here").await?;
    b.send(json!({"op":"leave"})).await?;
    b.event("left").await?;
    a.send(json!({"op":"join","room":room})).await?;
    if a.event("error").await?["code"] != "no_room" {
        return Err("empty room survived");
    }
    drop((a, b, c));
    Ok(elapsed)
}

async fn exercise<F: AsyncFnMut(SocketAddr) -> Result<Duration>>(
    cycles: usize,
    mut scenario: F,
) -> Result<Vec<Duration>> {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|_| "demo bind failed")?;
    let addr = listener.local_addr().map_err(|_| "port unavailable")?;
    let (stop, stopped) = oneshot::channel::<()>();
    let (count, mut remaining) = watch::channel(0);
    let serve = server::serve(
        listener,
        async {
            let _ = stopped.await;
        },
        count,
        None,
        None,
    );
    let play = async {
        let mut samples = Vec::new();
        for _ in 0..cycles {
            let sample = timeout(Duration::from_secs(5), async {
                let elapsed = scenario(addr).await?;
                remaining
                    .wait_for(|n| *n == 0)
                    .await
                    .map_err(|_| "server stopped")?;
                Ok(elapsed)
            })
            .await
            .map_err(|_| "demo deadline exceeded")??;
            samples.push(sample);
        }
        drop(stop);
        Ok(samples)
    };
    let (result, samples) = tokio::join!(serve, play);
    result?;
    samples
}

pub async fn run(cycles: usize) -> Result<()> {
    let start = Instant::now();
    let mut samples = exercise(cycles, exchange).await?;
    samples.sort();
    println!("OK guests=3 rooms=2 A->B=hello C=isolated remaining_tasks=0 remaining_rooms=0");
    if cycles > 1 {
        let percentile = |p: usize| samples[(cycles * p).div_ceil(100) - 1].as_micros();
        println!(
            "cycles={cycles} deliveries={cycles} errors=0 elapsed_ms={} p50_us={} p95_us={} p99_us={}",
            start.elapsed().as_millis(),
            percentile(50),
            percentile(95),
            percentile(99)
        );
    }
    Ok(())
}

#[cfg(test)]
mod fixtures;

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn isolation() {
        exercise(5, exchange).await.unwrap();
    }

    async fn invalid(addr: SocketAddr) -> Result<Duration> {
        assert_eq!(open(addr, "bad").await.err(), Some("invalid_ticket"));
        let ticket = guest(addr).await?;
        let first = open(addr, &ticket).await?;
        assert_eq!(open(addr, &ticket).await.err(), Some("invalid_ticket"));
        drop(first);
        let mut a = Player::new(addr).await?;
        let room = a.create().await?;
        let mut b = Player::new(addr).await?;
        for (text, expected) in [
            ("{".into(), "invalid_command"),
            (json!({"op":"invent"}).to_string(), "invalid_command"),
            (
                json!({"op":"say","room":room,"from":a.id,"text":"fake"}).to_string(),
                "invalid_command",
            ),
            (
                json!({"op":"say","room":room,"text":"fake"}).to_string(),
                "not_member",
            ),
        ] {
            b.ws.send(Message::text(text)).await.unwrap();
            assert_eq!(b.event("error").await?["code"], expected);
        }
        b.send(json!({"op":"join","room":room})).await?;
        b.event("joined").await?;
        b.send(json!({"op":"say","room":room,"from":a.id,"text":"fake"}))
            .await?;
        assert_eq!(b.event("error").await?["code"], "invalid_command");
        b.send(json!({"op":"say","room":room,"text":"x".repeat(1025)}))
            .await?;
        assert_eq!(b.event("error").await?["code"], "invalid_text");
        b.ws.send(Message::text("x".repeat(4097))).await.unwrap();
        let Some(Ok(Message::Close(Some(close)))) = b.ws.next().await else {
            panic!("missing size rejection")
        };
        assert_eq!(u16::from(close.code), 1009);
        a.say(&room, "healthy").await?;
        let mut c = Player::new(addr).await?;
        c.send(json!({"op":"join","room":room})).await?;
        c.event("joined").await?;
        let (sent, ()) = tokio::join!(a.send(json!({"op":"leave"})), async { drop(c) });
        sent?;
        a.event("left").await?;
        Ok(Duration::ZERO)
    }

    #[tokio::test]
    async fn protocol() {
        exercise(3, invalid).await.unwrap();
    }

    #[tokio::test]
    async fn shutdown_on_error() {
        let failure = exercise(1, async |addr| {
            let _socket = Player::new(addr).await?;
            Err("expected")
        })
        .await;
        assert_eq!(failure, Err("expected"));
    }
}

#[cfg(test)]
mod resume;
