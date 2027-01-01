//! Forward the move to the real owner but close the TLS connection after commit.
use super::*;
use rustls::{
    ServerConfig, ServerConnection, StreamOwned,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
};
use std::{
    io::{BufReader, Read, Write},
    net::{Shutdown, TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

pub(super) struct Fixture {
    listener: TcpListener,
    config: Arc<ServerConfig>,
}
#[derive(Default)]
pub(super) struct Record {
    pub requests: usize,
    pub commits: Vec<Value>,
}

impl Fixture {
    pub fn new(folder: &Path) -> Result<Self> {
        let config = ServerConfig::builder_with_provider(
            rustls::crypto::aws_lc_rs::default_provider().into(),
        )
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from_pem_file(folder.join("fullchain.pem"))?],
            PrivateKeyDer::from_pem_file(folder.join("privkey.pem"))?,
        )?;
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        Ok(Self {
            listener,
            config: Arc::new(config),
        })
    }
    pub fn port(&self) -> Result<u16> {
        Ok(self.listener.local_addr()?.port())
    }

    pub fn serve(self, done: &AtomicBool, game: &Game) -> Result<Record> {
        let mut record = Record::default();
        loop {
            match self.listener.accept() {
                Ok((stream, _)) => self.request(game, stream, &mut record)?,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    if done.load(Ordering::Acquire) {
                        return Ok(record);
                    }
                    thread::sleep(Duration::from_millis(5));
                }
                Err(e) => return Err(e.into()),
            }
        }
    }

    fn request(&self, game: &Game, mut socket: TcpStream, record: &mut Record) -> Result<()> {
        socket.set_nonblocking(false)?;
        socket.set_read_timeout(Some(Duration::from_secs(3)))?;
        socket.set_write_timeout(Some(Duration::from_secs(3)))?;
        let mut tls = ServerConnection::new(self.config.clone())?;
        // Default trust must reject the second authority before any HTTP operation.
        if tls.complete_io(&mut socket).is_err() {
            return Ok(());
        }
        let mut stream = StreamOwned::new(tls, socket);
        let mut reader = BufReader::new(&mut stream);
        let raw = wire::headers(&mut reader)?;
        record.requests += 1;
        let mut fields = [httparse::EMPTY_HEADER; 64];
        let mut request = httparse::Request::new(&mut fields);
        ensure!(
            request.parse(&raw)?.is_complete() && request.method == Some("POST"),
            "Expected POST"
        );
        let op = request
            .path
            .and_then(|s| s.strip_prefix("/v1/rpc/"))
            .context("Expected RPC path")?;
        ensure!(
            matches!(op, "match.route" | "match.get" | "match.move"),
            "Unexpected operation on the game owner"
        );
        let auth = request
            .headers
            .iter()
            .find(|f| f.name.eq_ignore_ascii_case("authorization"))
            .context("Missing Authorization")?;
        let token = std::str::from_utf8(auth.value)?
            .strip_prefix("Bearer ")
            .context("Invalid authorization header")?;
        let mut body = vec![0; wire::length(request.headers)?];
        ensure!(!body.is_empty(), "Empty RPC payload");
        reader.read_exact(&mut body)?;
        let reply = game.call(op, serde_json::from_slice(&body)?, Some(token), 200)?;
        if op == "match.move" {
            record.commits.push(reply);
            stream.sock.shutdown(Shutdown::Both)?;
        } else {
            let bytes = serde_json::to_vec(&reply)?;
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                bytes.len()
            )?;
            stream.write_all(&bytes)?;
            stream.conn.send_close_notify();
            stream.flush()?;
        }
        Ok(())
    }
}
