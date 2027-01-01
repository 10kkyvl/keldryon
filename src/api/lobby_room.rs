//! Private lobby sockets. PostgreSQL owns permission, one process owns delivery.
use super::{Api, ApiError, reply};
use crate::server::{IDLE, Reply, write_until};
use futures_util::{SinkExt, StreamExt};
use hyper::HeaderMap;
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};
use tokio::{
    net::TcpStream,
    sync::mpsc,
    time::{Instant, sleep_until, timeout},
};
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};

type Key = (i64, i64); // lobby, account
type Peers = HashMap<Key, mpsc::Sender<Message>>;
#[derive(Clone, Default)]
pub(super) struct Rooms(Arc<Mutex<Peers>>);

struct Connection<'a> {
    rooms: &'a Rooms,
    key: Key,
    inbox: mpsc::Receiver<Message>,
}

impl Rooms {
    fn peers(&self) -> MutexGuard<'_, Peers> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn connect(&self, key: Key) -> Connection<'_> {
        let (out, inbox) = mpsc::channel(8);
        // The only strong sender lives in this map. Replacement and eviction
        // close the old receiver even when it still has queued messages.
        self.peers().insert(key, out);
        Connection {
            rooms: self,
            key,
            inbox,
        }
    }
}

impl Drop for Connection<'_> {
    fn drop(&mut self) {
        let mut peers = self.rooms.peers();
        if !self.inbox.is_closed() {
            peers.remove(&self.key);
        }
    }
}

impl Connection<'_> {
    fn broadcast(&self, message: Message) {
        let mut peers = self.rooms.peers();
        if !self.inbox.is_closed() {
            peers.retain(|&(lobby, _), out| {
                lobby != self.key.0 || out.try_send(message.clone()).is_ok()
            });
        }
    }
}

#[derive(PartialEq)]
struct Seat {
    account: i64,
    number: i64,
}

struct Permission {
    api: Api,
    digest: [u8; 32],
    lobby: i64,
}

impl Permission {
    async fn check(&self) -> Result<(Seat, Instant), ApiError> {
        timeout(Duration::from_secs(2), self.snapshot())
            .await
            .map_err(|_| ApiError::unavailable())?
    }

    async fn snapshot(&self) -> Result<(Seat, Instant), ApiError> {
        let mut conn = self
            .api
            .pool
            .get()
            .await
            .map_err(|_| ApiError::unavailable())?;
        let tx = conn.transaction().await?;
        // Read both permissions in one fresh snapshot after any lobby change.
        // No database connection remains checked out during WebSocket I/O.
        tx.batch_execute(
            "SET LOCAL lock_timeout='1s'; SET LOCAL statement_timeout='1500ms';
             SET LOCAL idle_in_transaction_session_timeout='1s';
             SELECT pg_advisory_xact_lock_shared(384271, 6)",
        )
        .await?;
        let start = Instant::now();
        let row = tx.query_opt(
            "SELECT s.account_id, m.seat,
                    floor(extract(epoch FROM least(s.expires_at, m.heartbeat_at + interval '90 seconds')
                        - clock_timestamp()) * 1000)::bigint
             FROM keldryon.sessions s JOIN keldryon.accounts a ON a.id = s.account_id
             LEFT JOIN keldryon.lobby_members m ON m.account_id = a.id AND m.lobby_id = $2
             WHERE s.token_hash = $1 AND NOT a.disabled AND s.expires_at > clock_timestamp()",
            &[&&self.digest[..], &self.lobby],
        ).await?.ok_or_else(|| ApiError::new(401, "unauthorized"))?;
        let seat = Seat {
            account: row.try_get(0)?,
            number: row
                .try_get::<_, Option<i64>>(1)?
                .ok_or_else(ApiError::forbidden)?,
        };
        let ms: i64 = row.try_get(2)?;
        tx.commit().await?;
        let until = start + Duration::from_millis(ms.clamp(0, 90_000) as u64);
        if Instant::now() >= until {
            return Err(ApiError::forbidden());
        }
        Ok((seat, until))
    }
}

pub(crate) struct Access {
    permission: Permission,
    seat: Seat,
}

fn unique<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}

async fn admit(api: Option<&Api>, headers: &HeaderMap, limited: bool) -> Result<Access, ApiError> {
    if !crate::console::local_request(headers) {
        return Err(ApiError::forbidden());
    }
    let api = api.ok_or_else(|| ApiError::new(503, "database_disabled"))?;
    let lobby = unique(headers, "x-keldryon-lobby")
        .filter(|v| v.bytes().all(|c| c.is_ascii_digit()))
        .and_then(|v| v.parse().ok())
        .filter(|id| (1..=9_007_199_254_740_991).contains(id))
        .ok_or_else(ApiError::bad)?;
    let token = unique(headers, "authorization")
        .and_then(|v| v.strip_prefix("Bearer "))
        .filter(|v| v.len() == 64 && v.bytes().all(|c| c.is_ascii_hexdigit()))
        .ok_or_else(|| ApiError::new(401, "unauthorized"))?;
    if limited {
        api.admit("lobby.room", Some(token)).await?;
    }
    let permission = Permission {
        api: api.clone(),
        digest: Sha256::digest(token).into(),
        lobby,
    };
    let (seat, _) = permission.check().await?;
    Ok(Access { permission, seat })
}

pub(crate) async fn authorize(
    api: Option<&Api>,
    headers: &HeaderMap,
    limited: bool,
) -> Result<Access, Reply> {
    timeout(Duration::from_secs(4), admit(api, headers, limited))
        .await
        .unwrap_or_else(|_| Err(ApiError::unavailable()))
        .map_err(|e| reply(Err(e)))
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
enum Command {
    Say { text: String },
}

impl Access {
    async fn deadline(&self) -> Option<Instant> {
        let (seat, until) = self.permission.check().await.ok()?;
        // A leave and immediate rejoin can fall entirely between two reads.
        (seat == self.seat).then_some(until)
    }

    pub(crate) async fn run(self, mut ws: WebSocketStream<TcpStream>) {
        let Some(expiry) = self.deadline().await else {
            return;
        };
        let lobby = self.permission.lobby;
        let id = self.seat.account;
        let mut peer = self.permission.api.lobby_rooms.connect((lobby, id));
        let joined = json!({"event":"joined", "lobby_id":lobby, "id":id});
        if !write_until(expiry, ws.send(Message::text(joined.to_string()))).await {
            return;
        }
        let mut idle = Instant::now() + IDLE;
        loop {
            enum Event {
                Send(Message),
                Receive(Message),
                Recheck,
            }
            let event = tokio::select! {
                biased;
                _ = sleep_until(idle) => return,
                item = peer.inbox.recv() => match item {
                    Some(item) => Event::Send(item),
                    None => return,
                },
                input = ws.next() => match input {
                    Some(Ok(frame)) => {
                        idle = Instant::now() + IDLE;
                        Event::Receive(frame)
                    }
                    _ => return,
                },
                _ = tokio::time::sleep(Duration::from_secs(1)) => Event::Recheck,
            };
            let Some(until) = self.deadline().await else {
                return;
            };
            if peer.inbox.is_closed() || Instant::now() >= idle {
                return;
            }
            let output = match event {
                Event::Recheck => continue,
                Event::Send(item) => item,
                Event::Receive(Message::Text(raw)) => {
                    let code = match serde_json::from_str::<Command>(&raw) {
                        Ok(Command::Say { text }) if (1..=1024).contains(&text.len()) => {
                            let event = json!({"event":"message", "from":id, "text":text});
                            peer.broadcast(Message::text(event.to_string()));
                            continue;
                        }
                        Ok(_) => "invalid_text",
                        Err(_) => "invalid_command",
                    };
                    Message::text(json!({"event":"error","code":code}).to_string())
                }
                Event::Receive(Message::Ping(_) | Message::Close(_)) => {
                    if !write_until(until, ws.flush()).await {
                        return;
                    }
                    continue;
                }
                Event::Receive(Message::Pong(_)) => continue,
                Event::Receive(_) => return,
            };
            if !write_until(until.min(idle), ws.send(output)).await {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overflow_removes_only_the_slow_socket_and_drop_preserves_a_replacement() {
        let rooms = Rooms::default();
        let mut sender = rooms.connect((1, 1));
        let slow = rooms.connect((1, 2));
        let mut neighbor = rooms.connect((2, 3));
        for n in 0..9 {
            let message = Message::text(n.to_string());
            sender.broadcast(message.clone());
            assert!(sender.inbox.try_recv().unwrap() == message);
        }
        assert!(slow.inbox.is_closed());
        assert_eq!(slow.inbox.len(), 8);
        assert!(neighbor.inbox.is_empty());
        let mut replacement = rooms.connect((1, 2));
        drop(slow);
        sender.broadcast(Message::text("control"));
        assert!(replacement.inbox.try_recv().is_ok());
        neighbor.broadcast(Message::text("neighbor"));
        assert!(neighbor.inbox.try_recv().is_ok());
        drop((sender, replacement, neighbor));
        assert!(rooms.peers().is_empty());
    }
}
