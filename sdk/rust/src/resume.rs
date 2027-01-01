//! Opt-in v2 room membership. The resume proof never leaves this module.
use super::{EVENT_TIMEOUT, Error, Guest, TIMEOUT, is_hex, read, upgrade};
use crate::Https;
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

#[derive(Serialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ResumableCommand<'a> {
    Create,
    Join {
        room: &'a str,
    },
    Say {
        room: &'a str,
        text: &'a str,
        seq: i64,
    },
    Leave,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResumableRejection {
    InvalidCommand,
    InvalidText,
    AlreadyJoined,
    NoRoom,
    NotMember,
    RoomFull,
    RoomLimit,
    Unavailable,
    InvalidSequence,
}

#[derive(PartialEq, Eq)]
pub enum ResumableEvent {
    Joined {
        room: String,
        cursor: i64,
        next: i64,
    },
    Message {
        room: String,
        from: i64,
        text: String,
        seq: i64,
        cursor: i64,
    },
    Error {
        code: ResumableRejection,
    },
    Left,
}
redact!(ResumableEvent);

#[derive(Deserialize, Serialize)]
#[serde(tag = "event", rename_all = "snake_case", deny_unknown_fields)]
enum Packet {
    Joined {
        room: String,
        resume: String,
        cursor: i64,
        next: i64,
    },
    Message {
        room: String,
        from: i64,
        text: String,
        seq: i64,
        cursor: i64,
    },
    Error {
        code: ResumableRejection,
    },
    Left {},
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Resumed {
    event: String,
    id: i64,
    room: String,
    resume: String,
    cursor: i64,
    next: i64,
    gap: bool,
}

/// Current room head and next accepted send sequence. On a gap, request
/// a full snapshot from the game before applying any more events.
#[derive(Debug, PartialEq, Eq)]
pub struct ResumeInfo {
    pub cursor: i64,
    pub next: i64,
    pub gap: bool,
}

struct Seat {
    room: String,
    proof: String,
    cursor: i64,
    next: i64,
}

impl Seat {
    fn restore(&mut self, id: i64, p: Resumed) -> Result<ResumeInfo, Error> {
        if p.event != "resumed"
            || p.id != id
            || p.room != self.room
            || !is_hex(&p.resume, 32)
            || p.resume == self.proof
            || p.cursor < self.cursor
            || p.next < self.next
        {
            return Err(Error::local("invalid_response"));
        }
        let delta = p.cursor - self.cursor;
        if p.next - self.next > delta || (!p.gap && delta > 8) || (p.gap && delta == 0) {
            return Err(Error::local("invalid_response"));
        }
        self.proof = p.resume;
        // Retain the last consumed cursor until each replay packet is read.
        if p.gap {
            self.cursor = p.cursor;
            self.next = p.next;
        }
        Ok(ResumeInfo {
            cursor: p.cursor,
            next: p.next,
            gap: p.gap,
        })
    }
}

/// A blocking guest on /v2/ws. Keep this object across a short disconnect.
pub struct ResumableGuest {
    guest: Guest,
    seat: Option<Seat>,
}
redact!(ResumableGuest);

impl Https {
    pub fn resumable_guest(&self) -> Result<ResumableGuest, Error> {
        Ok(ResumableGuest {
            guest: Guest::connect_path(self, "/v2/ws")?,
            seat: None,
        })
    }
}
impl ResumableGuest {
    pub fn connect(port: u16) -> Result<Self, Error> {
        Https::loopback(port)?.resumable_guest()
    }

    pub fn id(&self) -> i64 {
        self.guest.id()
    }

    /// Close the socket. To relinquish the seat, send Leave and receive Left first.
    pub fn close(&mut self) -> Result<(), Error> {
        self.guest.close()
    }

    /// Make one attempt on the same destination after disconnect. A still_connected
    /// rejection can be retried while the previous socket is being released.
    pub fn resume(&mut self) -> Result<ResumeInfo, Error> {
        let seat = self.seat.as_mut().ok_or(Error::local("invalid_resume"))?;
        if self.guest.socket.is_some() {
            return Err(Error::local("still_connected"));
        }
        let mut socket = upgrade(
            &self.guest.dest,
            Instant::now() + TIMEOUT,
            "/v2/ws",
            &format!("Resume {}", seat.proof),
            Some(("x-keldryon-after", seat.cursor)),
        )?;
        let info = seat.restore(self.guest.id(), read(&mut socket, true)?)?;
        self.guest.socket = Some(socket);
        Ok(info)
    }

    /// Send once. An echo or the next sequence on resume confirms acceptance.
    pub fn send(&mut self, command: ResumableCommand<'_>) -> Result<(), Error> {
        if let ResumableCommand::Say { seq, .. } = command
            && !(1..=super::MAX_SAFE).contains(&seq)
        {
            return Err(Error::local("invalid_input"));
        }
        self.guest.send_packet(command)
    }

    pub fn recv(&mut self) -> Result<ResumableEvent, Error> {
        self.recv_timeout(EVENT_TIMEOUT)
    }

    /// Consume the next replayed or live packet. Timeouts close the socket.
    pub fn recv_timeout(&mut self, timeout: Duration) -> Result<ResumableEvent, Error> {
        let socket = self.guest.socket.as_mut().ok_or(Error::local("closed"))?;
        socket.get_mut().tcp.deadline = Instant::now() + timeout.min(EVENT_TIMEOUT);
        let result = read(socket, true).and_then(|packet| self.accept(packet));
        if result.is_err() {
            self.guest.socket = None;
        }
        result
    }

    fn accept(&mut self, packet: Packet) -> Result<ResumableEvent, Error> {
        let invalid = Error::local("invalid_response");
        match packet {
            Packet::Joined {
                room,
                resume,
                cursor,
                next,
            } if self.seat.is_none()
                && is_hex(&room, 32)
                && is_hex(&resume, 32)
                && cursor >= 0
                && next == 1 =>
            {
                self.seat = Some(Seat {
                    room: room.clone(),
                    proof: resume,
                    cursor,
                    next,
                });
                Ok(ResumableEvent::Joined { room, cursor, next })
            }
            Packet::Message {
                room,
                from,
                text,
                seq,
                cursor,
            } => {
                let seat = self.seat.as_mut().ok_or(invalid)?;
                if room != seat.room
                    || from < 1
                    || seq < 1
                    || !(1..=1024).contains(&text.len())
                    || cursor != seat.cursor + 1
                {
                    return Err(invalid);
                }
                if from == self.guest.id() {
                    if seq != seat.next {
                        return Err(invalid);
                    }
                    seat.next += 1;
                }
                seat.cursor = cursor;
                Ok(ResumableEvent::Message {
                    room,
                    from,
                    text,
                    seq,
                    cursor,
                })
            }
            Packet::Error { code } => Ok(ResumableEvent::Error { code }),
            Packet::Left {} => {
                self.seat = None;
                Ok(ResumableEvent::Left)
            }
            _ => Err(invalid),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resume_keeps_the_consumed_cursor_until_replay_or_gap() {
        let mut guest = ResumableGuest {
            guest: Guest {
                dest: Https::loopback(1).unwrap(),
                socket: None,
                id: 5,
                room: None,
            },
            seat: None,
        };
        let room = "a".repeat(32);
        let first = "b".repeat(32);
        let second = "c".repeat(32);
        guest
            .accept(Packet::Joined {
                room: room.clone(),
                resume: first.clone(),
                cursor: 7,
                next: 1,
            })
            .unwrap();
        let response = |proof: &str| Resumed {
            event: "resumed".into(),
            id: 5,
            room: room.clone(),
            resume: proof.into(),
            cursor: 9,
            next: 2,
            gap: false,
        };
        let seat = guest.seat.as_mut().unwrap();
        for stale in [
            response(&first),
            Resumed {
                id: 6,
                ..response(&second)
            },
            Resumed {
                cursor: 6,
                ..response(&second)
            },
        ] {
            assert_eq!(seat.restore(5, stale).unwrap_err().code, "invalid_response");
        }
        seat.restore(5, response(&second)).unwrap();
        assert_eq!(seat.cursor, 7);
        assert!(!format!("{guest:?}").contains(&second));
        let echo = |seq, cursor| Packet::Message {
            room: room.clone(),
            from: 5,
            seq,
            cursor,
            text: "own".into(),
        };
        assert_eq!(
            guest.accept(echo(1, 9)).unwrap_err().code,
            "invalid_response"
        );
        guest.accept(echo(1, 8)).unwrap();
        assert_eq!(
            guest.accept(echo(1, 9)).unwrap_err().code,
            "invalid_response"
        );
        let seat = guest.seat.as_mut().unwrap();
        assert_eq!((seat.cursor, seat.next), (8, 2));
        seat.restore(
            5,
            Resumed {
                gap: true,
                cursor: 17,
                ..response(&"d".repeat(32))
            },
        )
        .unwrap();
        assert_eq!(seat.cursor, 17);
        guest.accept(Packet::Left {}).unwrap();
        assert_eq!(guest.resume().unwrap_err().code, "invalid_resume");
    }
}
