use super::*;
use std::collections::VecDeque;
use subtle::ConstantTimeEq;

pub(super) const RESERVE: Duration = Duration::from_secs(15);
const EVENTS: usize = 8;
const HISTORY_BYTES: usize = 12 * 1024;

#[derive(Default)]
pub(super) struct History {
    pub cursor: u64,
    events: VecDeque<Message>,
    bytes: usize,
}

impl History {
    pub fn record(&mut self, cursor: u64, message: Message) {
        self.cursor = cursor;
        self.bytes += message.len();
        self.events.push_back(message);
        while self.bytes > HISTORY_BYTES || self.events.len() > EVENTS {
            let Some(first) = self.events.pop_front() else {
                break;
            };
            self.bytes -= first.len();
        }
    }

    fn packets(
        &self,
        id: Id,
        room: &str,
        proof: &str,
        next: u64,
        after: u64,
    ) -> (Vec<Message>, bool) {
        let missing = self.cursor - after;
        let gap = missing > self.events.len() as u64;
        let header = json!({
            "event":"resumed","id":id,"room":room,"resume":proof,
            "cursor":self.cursor,"next":next,"gap":gap
        });
        let mut packets = vec![Message::text(header.to_string())];
        if !gap {
            packets.extend(
                self.events
                    .iter()
                    .skip(self.events.len() - missing as usize)
                    .cloned(),
            );
        }
        (packets, gap)
    }
}

pub(super) struct Seat {
    pub proof: String,
    pub next: u64,
    floor: u64,
    claiming: bool,
}

impl Seat {
    pub fn new(proof: String, floor: u64) -> Self {
        Self {
            proof,
            next: 1,
            floor,
            claiming: false,
        }
    }
}

impl State {
    fn by_proof(&self, proof: &str) -> Option<Id> {
        self.peers.iter().find_map(|(&id, peer)| {
            let seat = peer.seat.as_ref()?;
            bool::from(seat.proof.as_bytes().ct_eq(proof.as_bytes())).then_some(id)
        })
    }

    pub(super) fn proof(&self) -> Result<String, Error> {
        let proof = secret()?;
        if self.by_proof(&proof).is_some() {
            return Err("unavailable");
        }
        Ok(proof)
    }
}

// The HTTP upgrade holds only this claim. Failure, timeout and cancellation
// release it without rotating the proof or extending either deadline.
pub struct Claim {
    hub: Hub,
    id: Id,
    after: u64,
}

impl Hub {
    pub fn claim(&self, proof: &str, after: u64) -> Result<Claim, Error> {
        let mut state = self.state();
        state.expire_sessions(Instant::now());
        let id = state.by_proof(proof).ok_or("invalid_resume")?;
        let State { peers, rooms, .. } = &mut *state;
        let peer = peers.get_mut(&id).ok_or("invalid_resume")?;
        let seat = peer.seat.as_mut().ok_or("invalid_resume")?;
        if peer.tx.is_some() || seat.claiming {
            return Err("still_connected");
        }
        let code = peer.room.as_ref().ok_or("invalid_resume")?;
        let room = rooms.get(code).ok_or("invalid_resume")?;
        let history = room.history.as_ref().ok_or("invalid_resume")?;
        if after < seat.floor || after > history.cursor {
            return Err("invalid_cursor");
        }
        // The replacement proof has the same fixed wire length. Recompute
        // under the lock at commit, since messages can arrive during upgrade.
        let (packets, _) = history.packets(id, code, proof, seat.next, after);
        if room.budget.available_permits() < packets.iter().map(Message::len).sum() {
            return Err("unavailable");
        }
        seat.claiming = true;
        Ok(Claim {
            hub: self.clone(),
            id,
            after,
        })
    }
}

impl Claim {
    pub fn finish(self) -> Result<(Client, Instant), Error> {
        let mut state = self.hub.state();
        state.expire_sessions(Instant::now());
        let proof = state.proof()?;
        let State {
            peers,
            rooms,
            deadlines,
            ..
        } = &mut *state;
        let peer = peers.get_mut(&self.id).ok_or("invalid_resume")?;
        let seat = peer.seat.as_mut().ok_or("invalid_resume")?;
        let code = peer.room.as_ref().ok_or("invalid_resume")?;
        let room = rooms.get(code).ok_or("invalid_resume")?;
        let history = room.history.as_ref().ok_or("invalid_resume")?;
        let (packets, gap) = history.packets(self.id, code, &proof, seat.next, self.after);
        // No concurrent broadcast can interleave replay with new delivery.
        // A failed enqueue drops this private outbox and all provisional charges.
        let (tx, rx, closed) = Outbox::pair();
        for item in packets {
            tx.push(item, Some(&room.budget))?;
        }
        seat.floor = if gap { history.cursor } else { self.after };
        seat.proof = proof;
        seat.claiming = false;
        peer.tx = Some(tx);
        deadlines.remove(&(peer.deadline, self.id));
        peer.deadline = peer.expires_at;
        deadlines.insert((peer.deadline, self.id));
        Ok((
            Client {
                id: self.id,
                hub: self.hub.clone(),
                rx,
                closed,
            },
            peer.expires_at,
        ))
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        let mut state = self.hub.state();
        if let Some(peer) = state.peers.get_mut(&self.id)
            && peer.tx.is_none()
            && let Some(seat) = peer.seat.as_mut()
        {
            seat.claiming = false;
        }
    }
}
