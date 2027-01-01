//! TLS and bounded HTTP for both the host checks and the isolated Linux player.
use anyhow::{Context, Result, bail, ensure};
use rustls::{
    ClientConfig, ClientConnection, RootCertStore, StreamOwned,
    pki_types::{CertificateDer, ServerName, pem::PemObject},
};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpStream, ToSocketAddrs},
    sync::Arc,
    time::Duration,
};

pub type Tls = StreamOwned<ClientConnection, TcpStream>;
pub struct Gateway {
    pub host: String,
    pub port: u16,
    config: Arc<ClientConfig>,
}

pub fn headers(reader: &mut impl BufRead) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut bounded = reader.take(16384);
    while bounded.read_until(b'\n', &mut bytes)? > 0 {
        if bytes.ends_with(b"\r\n\r\n") {
            return Ok(bytes);
        }
    }
    bail!("Incomplete or oversized HTTP headers")
}

pub fn length(fields: &[httparse::Header<'_>]) -> Result<usize> {
    let value = fields
        .iter()
        .find(|f| f.name.eq_ignore_ascii_case("content-length"))
        .context("Missing length")?
        .value;
    let size = std::str::from_utf8(value)?.parse::<usize>()?;
    ensure!(size <= 16384, "Unexpected HTTP body length");
    Ok(size)
}

impl Gateway {
    pub fn new(ca: &[u8], host: &str, port: u16) -> Result<Self> {
        let mut roots = RootCertStore::empty();
        roots.add(CertificateDer::from_pem_slice(ca)?)?;
        let config = ClientConfig::builder_with_provider(
            rustls::crypto::aws_lc_rs::default_provider().into(),
        )
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
        Ok(Self {
            host: host.to_owned(),
            port,
            config: Arc::new(config),
        })
    }
    pub fn connect(&self) -> Result<Tls> {
        let limit = Duration::from_secs(4);
        let addr = (self.host.as_str(), self.port)
            .to_socket_addrs()?
            .next()
            .context("Missing gateway address")?;
        let mut stream = TcpStream::connect_timeout(&addr, limit)?;
        stream.set_read_timeout(Some(limit))?;
        stream.set_write_timeout(Some(limit))?;
        let mut connection = ClientConnection::new(
            self.config.clone(),
            ServerName::try_from(self.host.clone())?,
        )?;
        connection.complete_io(&mut stream)?;
        Ok(StreamOwned::new(connection, stream))
    }
    pub fn request(
        &self,
        method: &str,
        path: &str,
        token: Option<&str>,
        body: &[u8],
        expected: u16,
    ) -> Result<Vec<u8>> {
        let mut stream = self.connect()?;
        let auth = token
            .map(|v| format!("Authorization: Bearer {v}\r\n"))
            .unwrap_or_default();
        write!(
            stream,
            "{method} {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nContent-Type: application/json\r\n{auth}Content-Length: {}\r\n\r\n",
            self.host,
            body.len()
        )?;
        stream.write_all(body)?;
        stream.flush()?;
        let mut reader = BufReader::new(stream);
        let raw = headers(&mut reader)?;
        let mut fields = [httparse::EMPTY_HEADER; 64];
        let mut reply = httparse::Response::new(&mut fields);
        ensure!(
            reply.parse(&raw)?.is_complete() && reply.code == Some(expected),
            "Unexpected gateway response for {method} {path}, expected {expected}, got {:?}",
            reply.code
        );
        let mut body = vec![0; length(reply.headers)?];
        reader.read_exact(&mut body)?;
        Ok(body)
    }
}
