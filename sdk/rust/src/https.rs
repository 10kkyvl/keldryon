use crate::{Error, MatchGetInput, MatchGetOutput, MatchMoveInput, MatchRouteInput, rpc::TIMEOUT};
use rustls::{ClientConfig, RootCertStore, crypto::aws_lc_rs, pki_types::ServerName};
use std::{
    collections::{HashMap, HashSet},
    net::Ipv4Addr,
    sync::Arc,
    time::Instant,
};
use ureq::tls::{PemItem, RootCerts, TlsConfig, parse_pem};

/// One trusted HTTPS origin. The same certificate policy applies to all WSS upgrades.
#[derive(Clone)]
pub struct Https {
    pub(crate) authority: String,
    pub(crate) tls: Option<Arc<Tls>>,
}

pub(crate) struct Tls {
    pub http: TlsConfig,
    pub ws: Arc<ClientConfig>,
    pub name: ServerName<'static>,
}
redact!(Https);

fn authority(origin: &str) -> Option<(&str, &str)> {
    let authority = origin.strip_prefix("https://")?;
    let host = if let Some((host, port)) = authority.split_once(':') {
        let n = port.parse::<u16>().ok()?;
        if n == 0 || n.to_string() != port {
            return None;
        }
        host
    } else {
        authority
    };
    if host.len() > 253
        || host.split('.').any(|part| {
            !(1..=63).contains(&part.len())
                || part.starts_with('-')
                || part.ends_with('-')
                || !part.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
    {
        return None;
    }
    let last = host.rsplit('.').next()?;
    if host.parse::<Ipv4Addr>().is_err()
        && (last.bytes().all(|c| c.is_ascii_digit())
            || last
                .strip_prefix("0x")
                .or_else(|| last.strip_prefix("0X"))
                .is_some_and(|n| n.bytes().all(|c| c.is_ascii_hexdigit())))
    {
        return None;
    }
    Some((authority, host))
}

impl Https {
    /// Accept https://host[:port] only. A PEM CA bundle replaces Mozilla's roots.
    pub fn new(origin: &str, ca_pem: Option<&[u8]>) -> Result<Self, Error> {
        let invalid = Error::local("invalid_origin");
        let (authority, host) = authority(origin).ok_or(invalid)?;
        let name = ServerName::try_from(host).map_err(|_| invalid)?.to_owned();
        let mut roots = RootCertStore::empty();
        let provider = Arc::new(aws_lc_rs::default_provider());
        let mut http = TlsConfig::builder().unversioned_rustls_crypto_provider(provider.clone());
        if let Some(pem) = ca_pem {
            let invalid = Error::local("invalid_ca");
            let mut certs = Vec::new();
            for item in parse_pem(pem) {
                let PemItem::Certificate(cert) = item.map_err(|_| invalid)? else {
                    return Err(invalid);
                };
                roots.add(cert.der().into()).map_err(|_| invalid)?;
                certs.push(cert);
            }
            if certs.is_empty() {
                return Err(invalid);
            }
            http = http.root_certs(RootCerts::from(certs));
        } else {
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        }
        let ws = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|_| Error::local("transport"))?
            .with_root_certificates(roots)
            .with_no_client_auth();
        Ok(Self {
            authority: authority.to_owned(),
            tls: Some(Arc::new(Tls {
                http: http.build(),
                ws: Arc::new(ws),
                name,
            })),
        })
    }

    // Private adapter preserves the port-only constructors. It can never be supplied
    // by an application as an entry in a secure worker map.
    pub(crate) fn loopback(port: u16) -> Result<Self, Error> {
        if port == 0 {
            return Err(Error::local("invalid_port"));
        }
        Ok(Self {
            authority: format!("127.0.0.1:{port}"),
            tls: None,
        })
    }
}

/// A snapshot after a lost reply does not identify the writer.
pub struct RoutedMove {
    pub snapshot: MatchGetOutput,
    pub source: &'static str,
}
redact!(RoutedMove);

/// Resolve up to six trusted workers. Never resend a move after losing the reply.
pub fn routed_move_https(
    nodes: &HashMap<String, Https>,
    entry: &str,
    token: &str,
    command: &MatchMoveInput,
) -> Result<RoutedMove, Error> {
    if !(1..=128).contains(&nodes.len()) || nodes.keys().any(String::is_empty) {
        return Err(Error::local("invalid_input"));
    }
    let deadline = Instant::now() + TIMEOUT;
    let player = |id: &str| {
        let mut client = nodes
            .get(id)
            .ok_or(Error::local("unknown_node"))?
            .player(token)?;
        client.0.deadline = Some(deadline);
        Ok::<_, Error>(client)
    };
    let mut seen = HashSet::new();
    let mut node = entry.to_owned();
    let match_id = command.match_id;
    for _ in 0..6 {
        if !seen.insert(node.clone()) {
            return Err(Error::local("route_loop"));
        }
        let client = player(&node)?;
        let route = client.match_route(&MatchRouteInput { match_id })?;
        if route.node != node {
            return Err(Error::local("unknown_node"));
        }
        if let Some(owner) = route.owner
            && owner != node
        {
            node = owner;
            continue;
        }
        let invalid = Error::local("invalid_response");
        return match client.match_move(command) {
            Ok(reply) => {
                if reply.match_id != match_id
                    || Some(reply.version) != command.version.checked_add(1)
                {
                    return Err(invalid);
                }
                let snapshot = serde_json::to_value(reply)
                    .and_then(serde_json::from_value)
                    .map_err(|_| invalid)?;
                Ok(RoutedMove {
                    snapshot,
                    source: "reply",
                })
            }
            Err(error) if matches!(error.code, "transport" | "timeout" | "unavailable") => {
                let snapshot = player(entry)?.match_get(&MatchGetInput { match_id })?;
                if snapshot.match_id != match_id || snapshot.version < command.version {
                    return Err(invalid);
                }
                if snapshot.version == command.version && snapshot.state == "playing" {
                    return Err(Error::local("outcome_unknown"));
                }
                Ok(RoutedMove {
                    snapshot,
                    source: "snapshot",
                })
            }
            Err(error) => Err(error),
        };
    }
    Err(Error::local("route_limit"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_explicit_https_origins() {
        for origin in [
            "http://localhost",
            "wss://localhost",
            "https://",
            "https://x/",
            "https://user@x",
            "https://x?q",
            "https://x#f",
            "https://x:0",
            "https://x:65536",
            "https://x:0443",
            "https://-x",
            "https://x..y",
            "https://127.1",
            "https://0x7f000001",
            "https://0177.0.0.1",
            "https://[::1]",
        ] {
            assert_eq!(Https::new(origin, None).unwrap_err().code, "invalid_origin");
        }
        assert_eq!(
            Https::new("https://localhost", Some(b"invalid"))
                .unwrap_err()
                .code,
            "invalid_ca"
        );
        let dest = Https::new("https://example.invalid:443", None).unwrap();
        assert!(!format!("{dest:?}").contains("example.invalid"));
        let nodes = HashMap::from([("entry".into(), dest)]);
        let command = MatchMoveInput {
            match_id: 1,
            version: 0,
            take: 1,
        };
        let error = routed_move_https(&nodes, "unknown", &"a".repeat(64), &command).unwrap_err();
        assert_eq!(error.code, "unknown_node");
        assert!(Error::local("outcome_unknown").outcome_unknown());
    }
}
