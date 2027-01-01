//! Guest admission and shared transport. Commands are never replayed automatically.
#[path = "resume.rs"]
pub mod resume;
use crate::{
    Error, Https, is_hex,
    rpc::{MAX_SAFE, TIMEOUT, post, strict_object},
};
use serde::{Deserialize, Serialize};
use std::{
    io::{self, Read, Write},
    net::{TcpStream, ToSocketAddrs},
    time::{Duration, Instant},
};
use tungstenite::{
    Error as WsError, HandshakeError, Message, WebSocket,
    client::{IntoClientRequest, client_with_config},
    http::HeaderValue,
    protocol::{CloseFrame, WebSocketConfig, frame::coding::CloseCode},
};

// Let the relay enforce its 60-second idle limit before our receive deadline.
const EVENT_TIMEOUT: Duration = Duration::from_secs(65);

/// Only the server assigns a sender ID.
/// ```compile_fail
/// use keldryon_sdk::GuestCommand;
/// let forged = GuestCommand::Say { room: "example", text: "hello", from: 1 };
/// ```
#[derive(Serialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum GuestCommand<'a> {
    Create,
    Join { room: &'a str },
    Say { room: &'a str, text: &'a str },
    Leave,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuestRejection {
    InvalidCommand,
    InvalidText,
    AlreadyJoined,
    NoRoom,
    NotMember,
    RoomFull,
    RoomLimit,
    Unavailable,
}

/// Rejections are recoverable events and leave the connection open.
#[derive(PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case", deny_unknown_fields)]
pub enum GuestEvent {
    Joined {
        room: String,
    },
    Left {},
    Message {
        room: String,
        from: i64,
        text: String,
    },
    Error {
        code: GuestRejection,
    },
}
redact!(GuestEvent);

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Hello {
    event: String,
    id: i64,
}

// Use one deadline across partial frames, control messages and handshake I/O.
// A socket timeout set only once would restart for every read.
pub(crate) struct Stream {
    pub(crate) tcp: TimedTcp,
    tls: Option<Box<rustls::ClientConnection>>,
}
impl Read for Stream {
    fn read(&mut self, data: &mut [u8]) -> io::Result<usize> {
        match self.tls.as_deref_mut() {
            Some(tls) => rustls::Stream::new(tls, &mut self.tcp).read(data),
            None => self.tcp.read(data),
        }
    }
}
impl Write for Stream {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        match self.tls.as_deref_mut() {
            Some(tls) => rustls::Stream::new(tls, &mut self.tcp).write(data),
            None => self.tcp.write(data),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self.tls.as_deref_mut() {
            Some(tls) => rustls::Stream::new(tls, &mut self.tcp).flush(),
            None => self.tcp.flush(),
        }
    }
}

pub(crate) struct TimedTcp {
    tcp: TcpStream,
    pub(crate) deadline: Instant,
}

fn remaining(deadline: Instant) -> io::Result<Duration> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(io::ErrorKind::TimedOut.into());
    }
    Ok(left)
}

impl Read for TimedTcp {
    fn read(&mut self, data: &mut [u8]) -> io::Result<usize> {
        self.tcp.set_read_timeout(Some(remaining(self.deadline)?))?;
        self.tcp.read(data)
    }
}

impl Write for TimedTcp {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        // A control reply sent during recv also has a six-second write limit.
        self.tcp
            .set_write_timeout(Some(remaining(self.deadline)?.min(TIMEOUT)))?;
        self.tcp.write(data)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.tcp.flush()
    }
}

fn io_error(error: io::Error) -> Error {
    match error.kind() {
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => Error::local("timeout"),
        _ => Error::local("transport"),
    }
}

pub(crate) fn ws_error(error: WsError) -> Error {
    match error {
        WsError::Io(e) => io_error(e),
        WsError::Protocol(tungstenite::error::ProtocolError::ResetWithoutClosingHandshake) => {
            Error::local("transport")
        }
        WsError::Capacity(_) | WsError::Protocol(_) | WsError::Utf8(_) => {
            Error::local("invalid_response")
        }
        WsError::Http(response) if response.status() == 429 => Error::new(429, "rate_limited"),
        WsError::Http(response) if response.status() == 401 => Error::new(401, "invalid_ticket"),
        _ => Error::local("transport"),
    }
}

pub(crate) type Socket = WebSocket<Stream>;

fn open(dest: &Https, deadline: Instant, path: &str) -> Result<Socket, Error> {
    let (status, body) = post(dest, "/v1/guest", None, &[], 64, Some(deadline))?;
    let ticket = match (status, std::str::from_utf8(&body)) {
        (201, Ok(ticket)) if is_hex(ticket, 32) => ticket,
        (429, Ok("rate_limited")) => return Err(Error::new(status, "rate_limited")),
        (429, Ok("ticket_limit")) => return Err(Error::new(status, "ticket_limit")),
        (503, Ok("unavailable")) => return Err(Error::new(status, "unavailable")),
        _ => return Err(Error::new(status, "invalid_response")),
    };
    upgrade(dest, deadline, path, &format!("Bearer {ticket}"), None)
}

pub(crate) fn upgrade(
    dest: &Https,
    deadline: Instant,
    path: &str,
    authorization: &str,
    extra: Option<(&'static str, i64)>,
) -> Result<Socket, Error> {
    let scheme = if dest.tls.is_some() { "wss" } else { "ws" };
    let mut request = format!("{scheme}://{}{path}", dest.authority)
        .into_client_request()
        .map_err(ws_error)?;
    let mut header =
        HeaderValue::from_str(authorization).map_err(|_| Error::local("invalid_response"))?;
    header.set_sensitive(true);
    request.headers_mut().insert("authorization", header);

    if let Some((name, value)) = extra {
        request.headers_mut().insert(name, HeaderValue::from(value));
    }
    let address = if dest.authority.contains(':') {
        dest.authority.clone()
    } else {
        format!("{}:443", dest.authority)
    };
    let mut result = Err(io::ErrorKind::AddrNotAvailable.into());
    for addr in address.to_socket_addrs().map_err(io_error)? {
        result = TcpStream::connect_timeout(&addr, remaining(deadline).map_err(io_error)?);
        if result.is_ok() {
            break;
        }
    }
    let tcp = TimedTcp {
        tcp: result.map_err(io_error)?,
        deadline,
    };
    let tls = dest
        .tls
        .as_ref()
        .map(|tls| rustls::ClientConnection::new(tls.ws.clone(), tls.name.clone()).map(Box::new))
        .transpose()
        .map_err(|_| Error::local("transport"))?;
    let config = WebSocketConfig::default()
        .read_buffer_size(8192)
        .write_buffer_size(0)
        .max_write_buffer_size(16 * 1024)
        .max_message_size(Some(8192))
        .max_frame_size(Some(8192));
    // Supply our own stream. The single handshake cannot follow redirects.
    match client_with_config(request, Stream { tcp, tls }, Some(config)) {
        Ok((socket, _)) => Ok(socket),
        Err(HandshakeError::Failure(WsError::Http(response))) if path == "/arena" => {
            let status = response.status().as_u16();
            let code = match status {
                400 => "invalid_input",
                401 if extra.is_some() => "unauthorized",
                401 => "invalid_ticket",
                404 => "not_found",
                409 => "conflict",
                410 => "expired",
                429 => "rate_limited",
                503 => "unavailable",
                _ => "transport",
            };
            Err(Error::new(status, code))
        }
        Err(HandshakeError::Failure(WsError::Http(response))) if extra.is_some() => {
            let status = response.status().as_u16();
            let code = match status {
                400 => "invalid_cursor",
                401 => "invalid_resume",
                409 => "still_connected",
                429 => "rate_limited",
                503 => "unavailable",
                _ => "transport",
            };
            Err(Error::new(status, code))
        }
        Err(HandshakeError::Failure(error)) => Err(ws_error(error)),
        Err(HandshakeError::Interrupted(_)) => Err(Error::local("timeout")),
    }
}

pub(crate) fn read<T: serde::de::DeserializeOwned + Serialize>(
    socket: &mut Socket,
    v2: bool,
) -> Result<T, Error> {
    loop {
        remaining(socket.get_ref().tcp.deadline).map_err(io_error)?;
        match socket.read().map_err(ws_error)? {
            Message::Text(text) => return strict_object(0, text.as_bytes()),
            Message::Ping(_) => socket.flush().map_err(ws_error)?,
            Message::Pong(_) => continue,
            Message::Close(frame) => {
                return Err(Error::local(match frame.map(|f| u16::from(f.code)) {
                    Some(4001) => "session_expired",
                    Some(4002) if v2 => "queue_full",
                    _ => "transport",
                }));
            }
            _ => return Err(Error::local("invalid_response")),
        }
    }
}

/// A blocking, single-consumer WebSocket. Polls the socket directly without an event queue.
pub struct Guest {
    dest: Https,
    socket: Option<Socket>,
    id: i64,
    room: Option<String>,
}
redact!(Guest);

impl Https {
    pub fn guest(&self) -> Result<Guest, Error> {
        Guest::connect_path(self, "/v1/ws")
    }
}

impl Guest {
    /// Request a ticket, upgrade once and validate the initial hello within six seconds.
    pub fn connect(port: u16) -> Result<Self, Error> {
        Https::loopback(port)?.guest()
    }

    fn connect_path(dest: &Https, path: &str) -> Result<Self, Error> {
        let mut socket = open(dest, Instant::now() + TIMEOUT, path)?;
        let hello: Hello = read(&mut socket, path == "/v2/ws")?;
        if hello.event != "hello" || !(1..=MAX_SAFE).contains(&hello.id) {
            return Err(Error::local("invalid_response"));
        }
        Ok(Self {
            dest: dest.clone(),
            socket: Some(socket),
            id: hello.id,
            room: None,
        })
    }

    pub fn id(&self) -> i64 {
        self.id
    }

    /// Open a fresh identity on the same destination. Previous membership is lost.
    pub fn reconnect(&mut self) -> Result<(), Error> {
        self.close()?;
        *self = self.dest.guest()?;
        Ok(())
    }

    /// A successful write does not prove delivery. Read the server event to confirm.
    pub fn send(&mut self, command: GuestCommand<'_>) -> Result<(), Error> {
        self.send_packet(command)
    }

    fn send_packet(&mut self, command: impl Serialize) -> Result<(), Error> {
        let socket = self.socket.as_mut().ok_or(Error::local("closed"))?;
        let mut buffer = [0; 4096];
        let mut cursor = &mut buffer[..];
        serde_json::to_writer(&mut cursor, &command).map_err(|_| Error::local("invalid_input"))?;
        let len = 4096 - cursor.len();
        let text =
            std::str::from_utf8(&buffer[..len]).map_err(|_| Error::local("invalid_input"))?;
        socket.get_mut().tcp.deadline = Instant::now() + TIMEOUT;
        if let Err(error) = socket.send(Message::text(text)) {
            self.socket = None;
            return Err(ws_error(error));
        }
        Ok(())
    }

    /// Wait up to 65 seconds. The relay may disconnect an idle guest after 60 seconds.
    /// A timeout, protocol error or disconnect ends this connection.
    pub fn recv(&mut self) -> Result<GuestEvent, Error> {
        self.recv_timeout(EVENT_TIMEOUT)
    }

    /// Shorten the wait for one complete event. Longer waits are capped at 65 seconds.
    /// Any timeout (including zero) discards the socket and any partial frame.
    pub fn recv_timeout(&mut self, timeout: Duration) -> Result<GuestEvent, Error> {
        let socket = self.socket.as_mut().ok_or(Error::local("closed"))?;
        socket.get_mut().tcp.deadline = Instant::now() + timeout.min(EVENT_TIMEOUT);
        let result = read(socket, false).and_then(|event| {
            match &event {
                GuestEvent::Joined { room } if self.room.is_none() && is_hex(room, 32) => {
                    self.room = Some(room.clone());
                }
                GuestEvent::Left {} => self.room = None,
                GuestEvent::Message { room, from, text }
                    if self.room.as_ref() == Some(room)
                        && (1..=MAX_SAFE).contains(from)
                        && (1..=1024).contains(&text.len()) => {}
                GuestEvent::Error { .. } => {}
                _ => return Err(Error::local("invalid_response")),
            }
            Ok(event)
        });
        if result.is_err() {
            self.socket = None;
        }
        result
    }

    /// Release the socket even if the close handshake fails. Safe to call twice.
    pub fn close(&mut self) -> Result<(), Error> {
        self.room = None;
        let Some(mut socket) = self.socket.take() else {
            return Ok(());
        };
        socket.get_mut().tcp.deadline = Instant::now() + Duration::from_secs(2);
        socket
            .close(Some(CloseFrame {
                code: CloseCode::Normal,
                reason: "".into(),
            }))
            .map_err(ws_error)?;
        loop {
            match socket.read() {
                Ok(Message::Close(_)) | Err(WsError::ConnectionClosed) => return Ok(()),
                Err(error) => return Err(ws_error(error)),
                _ => continue,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, TcpListener};
    use tungstenite::protocol::Role;

    #[test]
    fn ordinary_pause_outlasts_admission_but_partial_frame_timeout_is_final() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let tcp = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (peer, _) = listener.accept().unwrap();
        let mut peer = WebSocket::from_raw_socket(peer, Role::Server, None);
        let stream = Stream {
            tcp: TimedTcp {
                tcp,
                deadline: Instant::now() + TIMEOUT,
            },
            tls: None,
        };
        let mut guest = Guest {
            id: 1,
            dest: Https::loopback(listener.local_addr().unwrap().port()).unwrap(),
            room: None,
            socket: Some(WebSocket::from_raw_socket(stream, Role::Client, None)),
        };
        peer.send(Message::text(r#"{"event":"left"}"#)).unwrap();
        let before = Instant::now();
        assert_eq!(guest.recv().unwrap(), GuestEvent::Left {});
        let deadline = guest.socket.as_ref().unwrap().get_ref().tcp.deadline;
        assert!(deadline >= before + Duration::from_secs(65));
        assert!(deadline <= Instant::now() + Duration::from_secs(65));

        // Announce a text frame but withhold the rest of its payload.
        peer.get_mut().write_all(&[0x81, 12, b'{']).unwrap();
        let err = guest.recv_timeout(Duration::from_millis(20)).unwrap_err();
        assert_eq!(err.code, "timeout");
        assert_eq!(guest.recv().unwrap_err().code, "closed");
    }

    #[test]
    fn expired_io_deadline_does_not_restart() {
        let now = Instant::now();
        let error = remaining(now).unwrap_err();
        assert_eq!(io_error(error).code, "timeout");
        assert!(remaining(now + TIMEOUT).is_ok());
    }
}
