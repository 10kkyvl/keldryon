use crate::{Error, Https, Value, is_hex};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::time::{Duration, Instant};

pub(crate) const TIMEOUT: Duration = Duration::from_secs(6);
pub(crate) const MAX_SAFE: i64 = 9_007_199_254_740_991;
const MAX_REQUEST: usize = 16 * 1024;
const MAX_RESPONSE: u64 = 4 * 1024 * 1024;

const CODES: &[&str] = &[
    "invalid_input",
    "unauthorized",
    "forbidden",
    "admin_disabled",
    "not_found",
    "ticket_expired",
    "conflict",
    "object_limit",
    "too_large",
    "json_required",
    "rate_limited",
    "not_owner",
    "region_unavailable",
    "capacity_full",
    "budget_exceeded",
    "queue_full",
    "database_disabled",
    "unavailable",
];

/// Anonymous registration and login.
pub struct PublicClient(pub(crate) Rpc);
/// Player operations for one session. Create a new client after login or rotation.
pub struct PlayerClient(pub(crate) Rpc);
/// Operator RPCs. Keep this key in a trusted process.
pub struct AdminClient(pub(crate) Rpc);
/// Dedicated game process with one allocation token.
pub struct ServerClient(pub(crate) Rpc);
redact!(PublicClient);
redact!(PlayerClient);
redact!(AdminClient);
redact!(ServerClient);

impl PublicClient {
    pub fn new(port: u16) -> Result<Self, Error> {
        Https::loopback(port)?.public()
    }
}

impl Https {
    pub fn public(&self) -> Result<PublicClient, Error> {
        Ok(PublicClient(Rpc::new(self, None)))
    }
}

impl PlayerClient {
    pub fn new(port: u16, token: &str) -> Result<Self, Error> {
        Https::loopback(port)?.player(token)
    }
}

impl Https {
    pub fn player(&self, token: &str) -> Result<PlayerClient, Error> {
        if !is_hex(token, 64) {
            return Err(Error::local("invalid_credentials"));
        }
        Ok(PlayerClient(Rpc::new(self, Some(token))))
    }
}

impl AdminClient {
    pub fn new(port: u16, key: &str) -> Result<Self, Error> {
        if !(32..=128).contains(&key.len())
            || !key
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        {
            return Err(Error::local("invalid_credentials"));
        }
        Ok(AdminClient(Rpc::new(&Https::loopback(port)?, Some(key))))
    }
}

impl ServerClient {
    pub fn new(port: u16, token: &str) -> Result<Self, Error> {
        if !token.strip_prefix("arena_").is_some_and(|v| is_hex(v, 64)) {
            return Err(Error::local("invalid_credentials"));
        }
        Ok(ServerClient(Rpc::new(&Https::loopback(port)?, Some(token))))
    }
}

pub(crate) struct Rpc {
    dest: Https,
    pub(crate) deadline: Option<Instant>,
    token: Option<String>,
}

impl Rpc {
    fn new(dest: &Https, token: Option<&str>) -> Self {
        Self {
            dest: dest.clone(),
            deadline: None,
            token: token.map(str::to_owned),
        }
    }

    pub(crate) fn call<T: Serialize, R: DeserializeOwned + Serialize>(
        &self,
        op: &'static str,
        input: &T,
    ) -> Result<R, Error> {
        let mut bytes = [0; MAX_REQUEST];
        let mut cursor = &mut bytes[..];
        serde_json::to_writer(&mut cursor, input).map_err(|_| Error::local("invalid_input"))?;
        let len = MAX_REQUEST - cursor.len();
        let body = &bytes[..len];
        if !serde_json::from_slice::<Value>(body).is_ok_and(|v| safe_json(&v, 128)) {
            return Err(Error::local("invalid_input"));
        }

        let path = format!("/v1/rpc/{op}");
        let (status, data) = post(
            &self.dest,
            &path,
            self.token.as_deref(),
            body,
            MAX_RESPONSE,
            self.deadline,
        )?;
        decode(status, &data)
    }
}

pub(crate) fn safe_json(value: &Value, remaining: usize) -> bool {
    if remaining == 0 {
        return false;
    }
    match value {
        Value::Number(n) => n.as_f64().is_some_and(|v| v.abs() <= MAX_SAFE as f64),
        Value::Array(a) => a.iter().all(|item| safe_json(item, remaining - 1)),
        Value::Object(o) => o.values().all(|item| safe_json(item, remaining - 1)),
        _ => true,
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Rejection {
    error: String,
}

pub(crate) fn strict_object<T: DeserializeOwned + Serialize>(
    status: u16,
    data: &[u8],
) -> Result<T, Error> {
    let invalid = Error::new(status, "invalid_response");
    let value: Value = serde_json::from_slice(data).map_err(|_| invalid)?;
    if !value.is_object() || !safe_json(&value, 128) {
        return Err(invalid);
    }
    // Decode the original bytes to catch duplicate fields. Serde also
    // accepts positional arrays for structs, including nested objects.
    // Require the exact object shape at every level.
    let result: T = serde_json::from_slice(data).map_err(|_| invalid)?;
    if serde_json::to_value(&result).map_err(|_| invalid)? != value {
        return Err(invalid);
    }
    Ok(result)
}

fn decode<R: DeserializeOwned + Serialize>(status: u16, data: &[u8]) -> Result<R, Error> {
    if status == 200 {
        return strict_object(status, data);
    }
    if status >= 400 {
        let rejection: Rejection = strict_object(status, data)?;
        if let Some(code) = CODES.iter().find(|&&code| code == rejection.error) {
            return Err(Error::new(status, code));
        }
    }
    Err(Error::new(status, "invalid_response"))
}

fn transport(status: u16, error: ureq::Error) -> Error {
    let code = match error {
        ureq::Error::Timeout(_) => "timeout",
        ureq::Error::BodyExceedsLimit(_) => "invalid_response",
        _ => "transport",
    };
    Error::new(status, code)
}

// A fresh agent per call prevents reuse of connections or state across roles.
pub(crate) fn post(
    dest: &Https,
    path: &str,
    token: Option<&str>,
    body: &[u8],
    limit: u64,
    deadline: Option<Instant>,
) -> Result<(u16, Vec<u8>), Error> {
    let timeout = deadline.map_or(TIMEOUT, |d| d.saturating_duration_since(Instant::now()));
    if timeout.is_zero() {
        return Err(Error::local("timeout"));
    }
    let mut builder = ureq::Agent::config_builder();
    let scheme = if let Some(tls) = &dest.tls {
        builder = builder.tls_config(tls.http.clone()).https_only(true);
        "https"
    } else {
        "http"
    };
    let agent = builder
        .proxy(None)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(timeout))
        .max_response_header_size(16 * 1024)
        .build()
        .new_agent();
    let mut req = agent.post(format!("{scheme}://{}{path}", dest.authority));
    if !body.is_empty() {
        req = req.header("Content-Type", "application/json");
    }
    if let Some(token) = token {
        let mut header = ureq::http::HeaderValue::from_str(&format!("Bearer {token}"))
            .map_err(|_| Error::local("invalid_credentials"))?;
        header.set_sensitive(true);
        req = req.header("Authorization", header);
    }
    let mut response = req.send(body).map_err(|e| transport(0, e))?;
    let status = response.status().as_u16();
    if response.status().is_redirection() {
        return Err(Error::local("transport"));
    }
    let bytes = response
        .body_mut()
        .with_config()
        .limit(limit)
        .read_to_vec()
        .map_err(|e| transport(status, e))?;
    Ok((status, bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AdminIdentityProofInput, AdminPlayersInput, AdminPlayersOutput, ProfileGetOutput};

    #[test]
    fn omitted_is_not_null() {
        let args: AdminPlayersInput = serde_json::from_str("{}").unwrap();
        assert!(args.after.is_none());
        assert_eq!(serde_json::to_string(&args).unwrap(), "{}");
        assert!(serde_json::from_str::<AdminPlayersInput>(r#"{"after":null}"#).is_err());

        let body = r#"{"purpose":"login","subject":"sample","target_id":null}"#;
        let proof: AdminIdentityProofInput = serde_json::from_str(body).unwrap();
        assert_eq!(serde_json::to_string(&proof).unwrap(), body);
        assert!(
            serde_json::from_str::<AdminIdentityProofInput>(
                r#"{"purpose":"login","subject":"sample"}"#,
            )
            .is_err()
        );
    }

    #[test]
    fn exact_objects_including_arrays_of_rows() {
        let ok = br#"{"next":null,"players":[{"created_at":0,"disabled":false,"id":4,"name":"test","sessions":1}]}"#;
        let page = decode::<AdminPlayersOutput>(200, ok).unwrap();
        assert_eq!(page.next, None);
        assert_eq!(page.players[0].id, 4);
        for input in [
            r#"{"players":[]}"#,
            r#"{"next":null,"players":[],"extra":0}"#,
            r#"{"next":null,"next":3,"players":[]}"#,
            r#"{"next":null,"players":[[0,false,4,"test",1]]}"#,
            r#"{"next":null,"players":[{"id":null}]}"#,
            r#"{"next":null,"players":[{"created_at":0,"disabled":false,"id":4,"name":"test","sessions":1,"bad":1}]}"#,
            r#"[null,[]]"#,
        ] {
            assert_eq!(
                decode::<AdminPlayersOutput>(200, input.as_bytes()).unwrap_err(),
                Error::new(200, "invalid_response")
            );
        }
    }

    #[test]
    fn stored_json_preserves_fractions_and_safe_bounds() {
        let ok =
            br#"{"owner_id":1,"version":2,"data":[-9007199254740991,9007199254740991,0.25,null]}"#;
        let profile = decode::<ProfileGetOutput>(200, ok).unwrap();
        assert_eq!(
            profile.data,
            serde_json::json!([-MAX_SAFE, MAX_SAFE, 0.25, null])
        );
        for value in ["9007199254740992", "-9007199254740992", "1e400"] {
            let body = format!(r#"{{"owner_id":1,"version":2,"data":{{"values":[{value}]}}}}"#);
            assert_eq!(
                decode::<ProfileGetOutput>(200, body.as_bytes()).unwrap_err(),
                Error::new(200, "invalid_response")
            );
        }
    }

    #[test]
    fn unknown_errors_do_not_copy_text() {
        for body in [
            "private",
            r#"{"error":"private"}"#,
            r#"{"error":"conflict","message":"private"}"#,
            r#"["conflict"]"#,
        ] {
            let error = decode::<ProfileGetOutput>(500, body.as_bytes()).unwrap_err();
            assert_eq!(error, Error::new(500, "invalid_response"));
            assert!(!format!("{error:?} {error}").contains("private"));
        }
        let known = decode::<ProfileGetOutput>(409, br#"{"error":"conflict"}"#).unwrap_err();
        assert_eq!(known, Error::new(409, "conflict"));
        assert!(!known.outcome_unknown());
    }
}
