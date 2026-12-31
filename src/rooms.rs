use serde::Deserialize;
use serde_json::json;
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};
use tokio::{
    sync::{mpsc, oneshot},
    time::Instant,
};
use tokio_tungstenite::tungstenite::Message;

const MAX_TICKETS: usize = 128;
const MAX_ROOMS: usize = 32;
const CAPACITY: usize = 8;
const QUEUE: usize = 16;
const TICKET_TTL: Duration = Duration::from_secs(30);
pub const SESSION_TTL: Duration = Duration::from_secs(15 * 60);
type Id = u64;
type Error = &'static str;

fn secret() -> Result<String, Error> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| "unavailable")?;
    Ok(format!("{:032x}", u128::from_le_bytes(bytes)))
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
enum Command {
    Create {},
    Join { room: String },
    Say { room: String, text: String },
    Leave {},
}

#[derive(serde::Serialize)]
#[serde(tag = "event", rename = "message")]
struct Broadcast<'a> {
    from: Id,
    room: &'a str,
    text: &'a str,
}

struct Peer {
    room: Option<String>,
    expires_at: Instant,
    tx: mpsc::Sender<Message>,
    // Dropping this also stops the reader when its queue is full.
    _lifetime: oneshot::Sender<()>,
}

#[derive(Default)]
pub struct State {
    tickets: HashMap<String, Instant>,
    next: Id,
    peers: HashMap<Id, Peer>,
    // Reject stale membership before a command even if the socket timer hasn't run.
    deadlines: BTreeSet<(Instant, Id)>,
    rooms: HashMap<String, HashSet<Id>>,
}

#[derive(Default, Clone)]
pub struct Hub(Arc<Mutex<State>>);

impl Hub {
    pub fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn connect(&self, expires_at: Instant) -> Result<Client, Error> {
        let mut s = self.state();
        let id = s.next.checked_add(1).ok_or("unavailable")?;
        s.next = id;
        let (tx, rx) = mpsc::channel(QUEUE);
        let (lifetime, closed) = oneshot::channel();
        s.deadlines.insert((expires_at, id));
        s.peers.insert(
            id,
            Peer {
                tx,
                expires_at,
                room: None,
                _lifetime: lifetime,
            },
        );
        s.push(
            id,
            Message::text(json!({"event":"hello","id":id}).to_string()),
        );
        Ok(Client {
            id,
            hub: self.clone(),
            rx,
            closed,
        })
    }
}

pub struct Client {
    id: Id,
    hub: Hub,
    pub rx: mpsc::Receiver<Message>,
    pub closed: oneshot::Receiver<()>,
}

impl Client {
    pub fn receive(&self, raw: &str) {
        let cmd = serde_json::from_str::<Command>(raw);
        let mut state = self.hub.state();
        state.expire_sessions(Instant::now());
        if !state.peers.contains_key(&self.id) {
            return;
        }
        let result = match cmd {
            Ok(cmd) => state.apply(self.id, cmd),
            Err(_) => Err("invalid_command"),
        };
        if let Err(code) = result {
            state.push(
                self.id,
                Message::text(json!({"event":"error","code":code}).to_string()),
            );
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.hub.state().remove(self.id)
    }
}

impl State {
    pub fn empty(&self) -> bool {
        self.peers.is_empty() && self.rooms.is_empty() && self.deadlines.is_empty()
    }
    fn expire_sessions(&mut self, now: Instant) {
        while let Some(&(deadline, id)) = self.deadlines.first() {
            if deadline > now {
                break;
            }
            self.remove(id);
        }
    }
    pub fn expire_tickets(&mut self, now: Instant) {
        self.tickets.retain(|_, until| *until > now);
    }
    pub fn issue(&mut self, now: Instant) -> Result<String, Error> {
        self.expire_tickets(now);
        if self.tickets.len() >= MAX_TICKETS {
            return Err("ticket_limit");
        }
        let token = secret()?;
        if self.tickets.contains_key(&token) {
            return Err("unavailable");
        }
        self.tickets.insert(token.clone(), now + TICKET_TTL);
        Ok(token)
    }

    pub fn redeem(&mut self, token: &str, now: Instant) -> bool {
        self.tickets.remove(token).is_some_and(|until| now < until)
    }

    fn leave(&mut self, id: Id) {
        let Some(room) = self.peers.get_mut(&id).and_then(|p| p.room.take()) else {
            return;
        };
        if let Some(members) = self.rooms.get_mut(&room) {
            members.remove(&id);
            if members.is_empty() {
                self.rooms.remove(&room);
            }
        }
    }
    fn remove(&mut self, id: Id) {
        self.leave(id);
        if let Some(peer) = self.peers.remove(&id) {
            self.deadlines.remove(&(peer.expires_at, id));
        }
    }
    fn push(&mut self, id: Id, msg: Message) {
        if self
            .peers
            .get(&id)
            .is_some_and(|p| p.tx.try_send(msg).is_err())
        {
            self.remove(id);
        }
    }

    fn enter(&mut self, id: Id, room: String) -> Result<(), Error> {
        let Some(peer) = self.peers.get_mut(&id) else {
            return Err("disconnected");
        };
        if peer.room.is_some() {
            return Err("already_joined");
        }
        let members = self.rooms.get_mut(&room).ok_or("no_room")?;
        if members.len() >= CAPACITY {
            return Err("room_full");
        }
        members.insert(id);
        peer.room = Some(room.clone());
        self.push(
            id,
            Message::text(json!({"event":"joined","room":room}).to_string()),
        );
        Ok(())
    }

    fn apply(&mut self, id: Id, command: Command) -> Result<(), Error> {
        match command {
            Command::Create {} => {
                if self.peers.get(&id).is_none_or(|p| p.room.is_some()) {
                    return Err("already_joined");
                }
                if self.rooms.len() >= MAX_ROOMS {
                    return Err("room_limit");
                }
                let room = secret()?;
                if self.rooms.contains_key(&room) {
                    return Err("unavailable");
                }
                self.rooms.insert(room.clone(), HashSet::new());
                self.enter(id, room)?;
            }
            Command::Join { room } => self.enter(id, room)?,
            Command::Leave {} => {
                self.leave(id);
                self.push(id, Message::text(r#"{"event":"left"}"#));
            }
            Command::Say { room, text } => {
                let members = self
                    .rooms
                    .get(&room)
                    .filter(|m| m.contains(&id))
                    .ok_or("not_member")?;
                if text.is_empty() || text.len() > 1024 {
                    return Err("invalid_text");
                }
                let recipients: Vec<_> = members.iter().copied().collect();
                let event = Broadcast {
                    from: id,
                    room: &room,
                    text: &text,
                };
                let msg = Message::text(serde_json::to_string(&event).map_err(|_| "unavailable")?);
                for target in recipients {
                    self.push(target, msg.clone());
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn connect(hub: &Hub) -> Client {
        hub.connect(Instant::now() + SESSION_TTL).unwrap()
    }

    fn event(client: &mut Client) -> serde_json::Value {
        let message = client.rx.try_recv().unwrap();
        serde_json::from_str(message.to_text().unwrap()).unwrap()
    }

    #[tokio::test(start_paused = true)]
    async fn session_expiry_precedes_fanout_and_last_room_join() {
        let hub = Hub::default();
        let mut first = connect(&hub);
        first.receive(r#"{"op":"create"}"#);
        let room = hub.state().rooms.keys().next().unwrap().clone();
        let join = json!({"op":"join","room":room}).to_string();
        let say = json!({"op":"say","room":room,"text":"ok"}).to_string();
        tokio::time::advance(Duration::from_secs(899)).await;
        let mut second = connect(&hub);
        second.receive(&join);
        for guest in [&mut first, &mut second] {
            assert_eq!(event(guest)["event"], "hello");
            assert_eq!(event(guest)["event"], "joined");
        }
        first.receive(&say);
        assert_eq!(event(&mut first)["from"], first.id);
        assert_eq!(event(&mut second)["from"], first.id);

        // The live guest gets the lock before the expired socket's timer runs.
        tokio::time::advance(Duration::from_secs(1)).await;
        second.receive(&say);
        assert_eq!(hub.state().rooms[&room].len(), 1);
        assert!(first.rx.is_empty());
        drop(first);
        assert_eq!(event(&mut second)["from"], second.id);

        let mut third = connect(&hub);
        assert_eq!(event(&mut third)["event"], "hello");
        third.receive(&join);
        assert_eq!(event(&mut third)["event"], "joined");
        second.receive(&say);
        assert_eq!(event(&mut third)["from"], second.id);
        third.receive(r#"{"op":"leave"}"#);
        assert_eq!(event(&mut third)["event"], "left");

        tokio::time::advance(Duration::from_secs(899)).await;
        third.receive(&join);
        assert_eq!(event(&mut third)["code"], "no_room");
        assert!(hub.state().rooms.is_empty());
        drop((second, third));
        assert!(hub.state().empty());
    }

    #[tokio::test(start_paused = true)]
    async fn session_expiry_blocks_sender_before_timer_cleanup() {
        let hub = Hub::default();
        let first = connect(&hub);
        first.receive(r#"{"op":"create"}"#);
        let room = hub.state().rooms.keys().next().unwrap().clone();
        tokio::time::advance(Duration::from_secs(899)).await;
        let mut second = connect(&hub);
        let say = json!({"op":"say","room":room,"text":"ok"}).to_string();
        assert_eq!(event(&mut second)["event"], "hello");
        second.receive(&say);
        assert_eq!(event(&mut second)["code"], "not_member");
        second.receive(&json!({"op":"join","room":room}).to_string());
        assert_eq!(event(&mut second)["event"], "joined");
        tokio::time::advance(Duration::from_secs(1)).await;
        first.receive(&say);
        assert!(second.rx.is_empty());
        second.receive(&say);
        assert_eq!(event(&mut second)["from"], second.id);
    }

    #[test]
    fn guest() {
        let mut state = State::default();
        let now = Instant::now();
        let ticket = state.issue(now).unwrap();
        assert!(!state.redeem(&ticket, now + TICKET_TTL));
        let ticket = state.issue(now).unwrap();
        assert!(state.redeem(&ticket, now));
        assert!(!state.redeem(&ticket, now));
        for _ in 0..MAX_TICKETS {
            state.issue(now).unwrap();
        }
        assert_eq!(state.issue(now), Err("ticket_limit"));
        assert!(state.issue(now + TICKET_TTL).is_ok());
    }

    #[test]
    fn cleanup() {
        let hub = Hub::default();
        let a = connect(&hub);
        let b = connect(&hub);
        a.receive(r#"{"op":"create"}"#);
        let room = hub.state().rooms.keys().next().unwrap().clone();
        hub.state().enter(b.id, room.clone()).unwrap();
        a.receive(r#"{"op":"leave"}"#);
        drop(a);
        hub.state().remove(1);
        assert_eq!(hub.state().rooms[&room].len(), 1);
        drop(b);
        assert!(hub.state().empty());
    }
    #[test]
    #[ignore = "release timing probe, run manually with --nocapture"]
    fn fanout_cost() {
        let hub = Hub::default();
        let mut users: Vec<_> = (0..CAPACITY).map(|_| connect(&hub)).collect();
        users[0].receive(r#"{"op":"create"}"#);
        let room = hub.state().rooms.keys().next().unwrap().clone();
        for user in &users[1..] {
            hub.state().enter(user.id, room.clone()).unwrap();
        }
        for user in &mut users {
            assert_eq!(event(user)["event"], "hello");
            assert_eq!(event(user)["room"], room);
        }
        let text = "x".repeat(128);
        let say = json!({"op":"say","room":room,"text":text}).to_string();
        let expected = json!({"event":"message","room":room,"from":users[0].id,"text":text});
        let mut times = Vec::with_capacity(20_000);
        let start = std::time::Instant::now();
        for i in 0..21_000 {
            let send = std::time::Instant::now();
            users[0].receive(&say);
            let cost = send.elapsed().as_nanos();
            if i >= 1_000 {
                times.push(cost);
            }
            for user in &mut users {
                assert_eq!(event(user), expected);
            }
        }
        let elapsed = start.elapsed().as_millis();
        times.sort_unstable();
        let rank = |p: usize| times[(times.len() * p).div_ceil(100) - 1];
        println!(
            "samples={} errors=0 elapsed_ms={elapsed} p50_ns={} p95_ns={} p99_ns={}",
            times.len(),
            rank(50),
            rank(95),
            rank(99)
        );
    }

    #[test]
    fn slow() {
        let hub = Hub::default();
        let mut fast = connect(&hub);
        let mut slow = connect(&hub);
        fast.receive(r#"{"op":"create"}"#);
        let room = hub.state().rooms.keys().next().unwrap().clone();
        hub.state().enter(slow.id, room.clone()).unwrap();
        for _ in 0..2 {
            fast.rx.try_recv().unwrap();
            slow.rx.try_recv().unwrap();
        }
        for _ in 0..=QUEUE {
            fast.receive(&json!({"op":"say","room":room,"text":"ok"}).to_string());
            assert!(
                fast.rx
                    .try_recv()
                    .unwrap()
                    .to_text()
                    .unwrap()
                    .contains("message")
            );
        }
        assert!(matches!(
            slow.closed.try_recv(),
            Err(oneshot::error::TryRecvError::Closed)
        ));
        assert_eq!(hub.state().rooms[&room].len(), 1);
    }

    #[test]
    fn limits() {
        let hub = Hub::default();
        let mut users = Vec::new();
        for _ in 0..MAX_ROOMS {
            let c = connect(&hub);
            c.receive(r#"{"op":"create"}"#);
            users.push(c);
        }
        let room = hub.state().rooms.keys().next().unwrap().clone();
        for _ in 1..CAPACITY {
            let c = connect(&hub);
            hub.state().enter(c.id, room.clone()).unwrap();
            users.push(c);
        }
        let c = connect(&hub);
        assert_eq!(hub.state().enter(c.id, room), Err("room_full"));
        assert_eq!(
            hub.state().apply(c.id, Command::Create {}),
            Err("room_limit")
        );
    }
}
