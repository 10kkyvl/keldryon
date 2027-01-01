//! Optional per-listener limits. A permit lives through a WebSocket upgrade.
//! Never retain a raw address, a header, or a bearer credential in the table.
use hyper::{HeaderMap, StatusCode, header::RETRY_AFTER};
use std::{
    collections::HashMap,
    hash::{BuildHasher, RandomState},
    net::IpAddr,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::Instant;

use crate::server::{Reply, response};

const TTL: Duration = Duration::from_secs(10);
const MAX_SOURCES: usize = 1024;
const ACTIVE: usize = 16;

struct Bucket {
    start: Instant,
    login: u16,
    guest: u16,
    rpc: u16,
    users: Arc<()>,
}

impl Bucket {
    fn new(now: Instant) -> Self {
        Self {
            start: now,
            login: 0,
            guest: 0,
            rpc: 0,
            users: Arc::new(()),
        }
    }

    fn take(&mut self, now: Instant, kind: Kind) -> Option<Arc<()>> {
        if now.duration_since(self.start) >= TTL {
            self.start = now;
            self.login = 0;
            self.guest = 0;
            self.rpc = 0;
        }
        // One reference belongs to the map. Resetting a timer cannot free a live socket.
        if Arc::strong_count(&self.users) > ACTIVE {
            return None;
        }
        let (count, limit) = match kind {
            Kind::Login => (&mut self.login, 6),
            Kind::Guest => (&mut self.guest, 24),
            Kind::Rpc => (&mut self.rpc, 240),
        };
        if *count >= limit {
            return None;
        }
        *count += 1;
        Some(self.users.clone())
    }
}

#[derive(Clone, Copy)]
pub enum Kind {
    Login,
    Rpc,
    Guest,
}

pub fn login(op: &str) -> bool {
    matches!(op, "auth.login" | "auth.register" | "auth.login_external")
}

pub struct Limits {
    proxy: Option<IpAddr>,
    key: RandomState,
    sources: Mutex<HashMap<u64, Bucket>>,
}

impl Limits {
    pub fn new(proxy: Option<IpAddr>) -> Self {
        Self {
            proxy: proxy.map(|ip| ip.to_canonical()),
            key: RandomState::new(),
            sources: Mutex::new(HashMap::new()),
        }
    }

    // A trusted proxy must overwrite this field with a single client IP.
    fn source(&self, peer: IpAddr, headers: &HeaderMap) -> Option<IpAddr> {
        let peer = peer.to_canonical();
        if self.proxy != Some(peer) {
            return Some(peer);
        }
        let mut chain = headers.get_all("x-forwarded-for").iter();
        let ip = chain.next()?.to_str().ok()?.parse::<IpAddr>().ok()?;
        chain.next().is_none().then(|| ip.to_canonical())
    }

    pub fn admit(&self, peer: IpAddr, headers: &HeaderMap, kind: Kind) -> Result<Arc<()>, Denied> {
        let ip = self.source(peer, headers).ok_or(Denied::InvalidSource)?;
        let key = self.key.hash_one(ip);
        let now = Instant::now();
        let mut entries = self.sources.lock().map_err(|_| Denied::Limited)?;
        if entries.len() >= MAX_SOURCES && !entries.contains_key(&key) {
            return Err(Denied::Limited);
        }
        entries
            .entry(key)
            .or_insert_with(|| Bucket::new(now))
            .take(now, kind)
            .ok_or(Denied::Limited)
    }

    pub fn sweep(&self, now: Instant) {
        if let Ok(mut entries) = self.sources.lock() {
            entries.retain(|_, b| {
                Arc::strong_count(&b.users) > 1 || now.duration_since(b.start) < TTL
            });
        }
    }
}

#[derive(Debug)]
pub enum Denied {
    InvalidSource,
    Limited,
}

impl Denied {
    pub fn reply(self, rpc: bool) -> Reply {
        let (status, code) = match self {
            Self::InvalidSource => (StatusCode::BAD_REQUEST, "invalid_source"),
            Self::Limited => (StatusCode::TOO_MANY_REQUESTS, "rate_limited"),
        };
        let mut reply = if rpc {
            let mut reply = response(status, serde_json::json!({"error":code}).to_string());
            reply.headers_mut().insert(
                hyper::header::CONTENT_TYPE,
                hyper::header::HeaderValue::from_static("application/json"),
            );
            reply
        } else {
            response(status, code)
        };
        if status == StatusCode::TOO_MANY_REQUESTS {
            reply
                .headers_mut()
                .insert(RETRY_AFTER, hyper::header::HeaderValue::from_static("10"));
        }
        reply
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn counters_expire_but_active_sockets_are_charged_until_drop() {
        let limits = Limits::new(None);
        let peer = IpAddr::from([127, 0, 0, 1]);
        let headers = HeaderMap::new();
        let take = |kind| limits.admit(peer, &headers, kind);
        for (kind, count) in [(Kind::Login, 6), (Kind::Rpc, 240), (Kind::Guest, 24)] {
            for _ in 0..count {
                take(kind).unwrap();
            }
            assert!(take(kind).is_err());
        }
        tokio::time::advance(TTL - Duration::from_millis(1)).await;
        assert!(take(Kind::Guest).is_err());
        tokio::time::advance(Duration::from_millis(1)).await;
        let mut held: Vec<_> = (0..ACTIVE).map(|_| take(Kind::Guest).unwrap()).collect();
        tokio::time::advance(TTL).await;
        limits.sweep(Instant::now());
        assert!(take(Kind::Rpc).is_err());
        held.pop();
        take(Kind::Rpc).unwrap();
        drop(held);
        tokio::time::advance(TTL).await;
        limits.sweep(Instant::now());
        assert!(limits.sources.lock().unwrap().is_empty());
    }

    #[test]
    fn bounded_sources_and_exact_proxy() {
        let proxy = IpAddr::from([127, 0, 0, 1]);
        let peer = IpAddr::from([127, 0, 0, 2]);
        let limits = Limits::new(Some(proxy));
        let mut headers = HeaderMap::new();
        assert!(limits.source(proxy, &headers).is_none());
        headers.append("x-forwarded-for", "192.0.2.1".parse().unwrap());
        assert_eq!(limits.source(peer, &headers), Some(peer));
        assert_eq!(
            limits.source(proxy, &headers),
            Some(IpAddr::from([192, 0, 2, 1]))
        );
        headers.append("x-forwarded-for", "192.0.2.2".parse().unwrap());
        assert!(limits.source(proxy, &headers).is_none());
        for n in 0..MAX_SOURCES {
            limits
                .admit(
                    IpAddr::from([10, 0, (n / 256) as u8, n as u8]),
                    &headers,
                    Kind::Rpc,
                )
                .unwrap();
        }
        assert!(limits.admit(peer, &headers, Kind::Rpc).is_err());
        assert_eq!(limits.sources.lock().unwrap().len(), MAX_SOURCES);
        limits.sweep(Instant::now() + TTL);
        assert!(limits.sources.lock().unwrap().is_empty());
    }
}
