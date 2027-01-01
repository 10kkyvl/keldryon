use serde::Deserialize;
use serde_json::json;
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};
use tokio::{
    sync::{Semaphore, oneshot},
    time::Instant,
};
use tokio_tungstenite::tungstenite::Message;

mod queue;
mod resume;
use queue::{Budget, Inbox, Outbox, ROOM_BYTES};
pub use resume::Claim;
use resume::{History, RESERVE, Seat};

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
    Join {
        room: String,
    },
    Say {
        room: String,
        text: String,
        #[serde(default, deserialize_with = "sequence")]
        seq: Option<u64>,
    },
    Leave {},
}

// Missing is v1, an explicit null is never a valid sequence.
fn sequence<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<u64>, D::Error> {
    u64::deserialize(input).map(Some)
}

#[derive(serde::Serialize)]
#[serde(tag = "event", rename = "message")]
struct Broadcast<'a> {
    from: Id,
    room: &'a str,
    text: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    seq: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cursor: Option<u64>,
}

struct Room {
    members: HashSet<Id>,
    budget: Budget,
    history: Option<History>,
}

struct Peer {
    room: Option<String>,
    expires_at: Instant,
    deadline: Instant,
    v2: bool,
    seat: Option<Seat>,
    tx: Option<Outbox>,
}

#[derive(Default)]
pub struct State {
    tickets: HashMap<String, Instant>,
    next: Id,
    peers: HashMap<Id, Peer>,
    // Reject stale membership before a command even if the socket timer hasn't run.
    deadlines: BTreeSet<(Instant, Id)>,
    rooms: HashMap<String, Room>,
}

#[derive(Default, Clone)]
pub struct Hub(Arc<Mutex<State>>);

impl Hub {
    pub fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn connect(&self, expires_at: Instant) -> Result<Client, Error> {
        self.open(expires_at, false)
    }

    pub fn open(&self, expires_at: Instant, v2: bool) -> Result<Client, Error> {
        let mut s = self.state();
        let id = s.next.checked_add(1).ok_or("unavailable")?;
        s.next = id;
        let (tx, rx, closed) = Outbox::pair();
        s.deadlines.insert((expires_at, id));
        s.peers.insert(
            id,
            Peer {
                tx: Some(tx),
                expires_at,
                deadline: expires_at,
                room: None,
                seat: None,
                v2,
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
    pub rx: Inbox,
    pub closed: oneshot::Receiver<()>,
}

impl Client {
    #[cfg(test)]
    pub fn room_budget(&self) -> Budget {
        let state = self.hub.state();
        let room = state.peers[&self.id].room.as_ref().unwrap();
        state.rooms[room].budget.clone()
    }

    pub fn receive(&self, raw: &str) {
        let cmd = serde_json::from_str::<Command>(raw);
        let mut state = self.hub.state();
        state.expire_sessions(Instant::now());
        if !state.owns(self.id, &self.rx) {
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
        self.hub
            .state()
            .disconnect(self.id, &self.rx, Instant::now())
    }
}

impl State {
    pub fn occupancy(&self) -> serde_json::Value {
        json!({"guests":self.peers.len(),"rooms":self.rooms.len(),"tickets":self.tickets.len(),
            "reserved":self.peers.values().filter(|p|p.tx.is_none()).count()})
    }

    pub fn empty(&self) -> bool {
        self.peers.is_empty() && self.rooms.is_empty() && self.deadlines.is_empty()
    }
    fn owns(&self, id: Id, rx: &Inbox) -> bool {
        self.peers
            .get(&id)
            .and_then(|p| p.tx.as_ref())
            .is_some_and(|tx| tx.owns(rx))
    }

    fn disconnect(&mut self, id: Id, rx: &Inbox, now: Instant) {
        if !self.owns(id, rx) {
            return;
        }
        let Some(peer) = self.peers.get_mut(&id) else {
            return;
        };
        if peer.seat.is_none() || now >= peer.expires_at {
            self.remove(id);
            return;
        }
        peer.tx = None;
        self.deadlines.remove(&(peer.deadline, id));
        peer.deadline = peer.expires_at.min(now + RESERVE);
        self.deadlines.insert((peer.deadline, id));
    }

    pub fn only_reservations(&self) -> bool {
        if self.peers.is_empty() {
            return self.empty();
        }
        self.peers
            .values()
            .all(|p| p.tx.is_none() && p.seat.is_some())
    }

    pub fn release_reservations(&mut self) {
        let ids: Vec<_> = self
            .peers
            .iter()
            .filter_map(|(&id, p)| p.tx.is_none().then_some(id))
            .collect();
        for id in ids {
            self.remove(id);
        }
    }

    pub fn sweep(&mut self, now: Instant) {
        self.expire_tickets(now);
        self.expire_sessions(now);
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
        let Some(peer) = self.peers.get_mut(&id) else {
            return;
        };
        peer.seat = None;
        let Some(room) = peer.room.take() else { return };
        if let Some(state) = self.rooms.get_mut(&room) {
            state.members.remove(&id);
            if state.members.is_empty() {
                self.rooms.remove(&room);
            }
        }
    }

    fn remove(&mut self, id: Id) {
        self.leave(id);
        if let Some(peer) = self.peers.remove(&id) {
            self.deadlines.remove(&(peer.deadline, id));
        }
    }

    fn overflow(&mut self, id: Id) {
        if let Some(tx) = self.peers.get_mut(&id).and_then(|p| p.tx.as_mut()) {
            crate::metrics::OVERFLOW.bump();
            tx.overflow();
        }
        self.remove(id);
    }

    fn push(&mut self, id: Id, msg: Message) {
        let Some(peer) = self.peers.get(&id) else {
            return;
        };
        let Some(tx) = &peer.tx else { return };
        let budget = peer
            .room
            .as_ref()
            .and_then(|r| self.rooms.get(r))
            .map(|r| &r.budget);
        if tx.push(msg, budget).is_err() {
            self.overflow(id);
        }
    }

    fn enter(&mut self, id: Id, room: String) -> Result<(), Error> {
        let peer = self.peers.get(&id).ok_or("disconnected")?;
        if peer.room.is_some() {
            return Err("already_joined");
        }
        let state = self
            .rooms
            .get(&room)
            .filter(|r| r.history.is_some() == peer.v2)
            .ok_or("no_room")?;
        if state.members.len() >= CAPACITY {
            return Err("room_full");
        }
        let mut joined = json!({"event":"joined","room":room});
        let seat = if let Some(history) = &state.history {
            let seat = Seat::new(self.proof()?, history.cursor);
            joined["resume"] = json!(seat.proof);
            joined["cursor"] = json!(history.cursor);
            joined["next"] = json!(seat.next);
            Some(seat)
        } else {
            None
        };
        // Refuse a full room before adding a seat or issuing its proof.
        let msg = Message::text(joined.to_string());
        let tx = peer.tx.as_ref().ok_or("disconnected")?;
        tx.push(msg, Some(&state.budget))?;
        let state = self.rooms.get_mut(&room).ok_or("no_room")?;
        let peer = self.peers.get_mut(&id).ok_or("disconnected")?;
        state.members.insert(id);
        peer.room = Some(room);
        peer.seat = seat;
        Ok(())
    }

    fn apply(&mut self, id: Id, command: Command) -> Result<(), Error> {
        let peer = self.peers.get(&id).ok_or("disconnected")?;
        match command {
            Command::Create {} => {
                if peer.room.is_some() {
                    return Err("already_joined");
                }
                if self.rooms.len() >= MAX_ROOMS {
                    return Err("room_limit");
                }
                let room = secret()?;
                if self.rooms.contains_key(&room) {
                    return Err("unavailable");
                }
                self.rooms.insert(
                    room.clone(),
                    Room {
                        members: HashSet::new(),
                        budget: Arc::new(Semaphore::new(ROOM_BYTES)),
                        history: peer.v2.then(History::default),
                    },
                );
                if let Err(error) = self.enter(id, room.clone()) {
                    self.rooms.remove(&room);
                    return Err(error);
                }
            }
            Command::Join { room } => self.enter(id, room)?,
            Command::Leave {} => {
                self.push(id, Message::text(r#"{"event":"left"}"#));
                self.leave(id);
            }
            Command::Say { room, text, seq } => {
                if seq.is_some() != peer.v2 {
                    return Err("invalid_command");
                }
                let state = self
                    .rooms
                    .get_mut(&room)
                    .filter(|r| r.members.contains(&id))
                    .ok_or("not_member")?;
                if text.is_empty() || text.len() > 1024 {
                    return Err("invalid_text");
                }
                let cursor = match &state.history {
                    Some(history) => Some(history.cursor.checked_add(1).ok_or("unavailable")?),
                    None => None,
                };
                let event = Broadcast {
                    from: id,
                    room: &room,
                    text: &text,
                    seq,
                    cursor,
                };
                let msg = Message::text(serde_json::to_string(&event).map_err(|_| "unavailable")?);
                if let (Some(history), Some(seq), Some(cursor)) = (&mut state.history, seq, cursor)
                {
                    let seat = self
                        .peers
                        .get_mut(&id)
                        .and_then(|p| p.seat.as_mut())
                        .ok_or("not_member")?;
                    if seq != seat.next {
                        return Err("invalid_sequence");
                    }
                    seat.next = seq.checked_add(1).ok_or("unavailable")?;
                    history.record(cursor, msg.clone());
                }
                let recipients: Vec<_> = state.members.iter().copied().collect();
                let budget = state.budget.clone();
                self.fanout(recipients, budget, msg);
            }
        }
        Ok(())
    }

    fn fanout(&mut self, recipients: Vec<Id>, budget: Budget, msg: Message) {
        let mut live = Vec::with_capacity(recipients.len());
        for id in recipients {
            let Some(tx) = self.peers.get(&id).and_then(|p| p.tx.as_ref()) else {
                continue;
            };
            if tx.fits(msg.len()) {
                live.push(id);
            } else {
                self.overflow(id);
            }
        }
        // Shed the biggest backlog first. Iteration order must never choose
        // a caught-up reader over a blocked one just because it came last.
        while live.len() * msg.len() > budget.available_permits() {
            let Some((index, _)) = live.iter().enumerate().max_by_key(|(_, id)| {
                self.peers
                    .get(id)
                    .and_then(|p| p.tx.as_ref())
                    .map(Outbox::backlog)
            }) else {
                break;
            };
            self.overflow(live.swap_remove(index));
        }
        for target in live {
            self.push(target, msg.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn connect(hub: &Hub) -> Client {
        hub.connect(Instant::now() + SESSION_TTL).unwrap()
    }

    fn event(client: &mut Client) -> serde_json::Value {
        let message = client.rx.try_recv().unwrap().message;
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
        assert_eq!(hub.state().rooms[&room].members.len(), 1);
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
        assert_eq!(hub.state().rooms[&room].members.len(), 1);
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
        let fast = connect(&hub);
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
                    .message
                    .to_text()
                    .unwrap()
                    .contains("message")
            );
        }
        assert!(matches!(slow.closed.try_recv(), Ok(())));
        assert_eq!(hub.state().rooms[&room].members.len(), 1);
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

#[cfg(test)]
mod limits;

#[cfg(test)]
mod restore_tests;
