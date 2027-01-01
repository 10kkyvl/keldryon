//! Optional persistent API. The relay does not depend on a running database.
mod admin;
pub(crate) mod arena_resume;
mod auth;
mod budget;
mod cluster;
mod data;
mod dispatch;
mod economy;
mod game;
mod incidents;
mod lease;
mod lobby;
pub(crate) mod lobby_room;
mod match_recovery;
mod party;
mod rules;
mod season;
mod social;
mod spectator;
mod stream;
mod team;
mod tournament;

use crate::server::{Reply, response};
use deadpool_postgres::{Manager, Pool};
use http_body_util::{BodyExt, Limited};
use hyper::{Request, StatusCode, body::Incoming, header};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use tokio::time::timeout;
use tokio_postgres::{Config, NoTls, error::SqlState};

const MIGRATIONS: &[&str] = &[
    include_str!("../../migrations/0001_schema.sql"),
    include_str!("../../migrations/0002_auth.sql"),
    include_str!("../../migrations/0003_data.sql"),
    include_str!("../../migrations/0004_economy.sql"),
    include_str!("../../migrations/0005_game.sql"),
    include_str!("../../migrations/0006_lobby.sql"),
    include_str!("../../migrations/0007_social.sql"),
    include_str!("../../migrations/0008_admin.sql"),
    include_str!("../../migrations/0009_lease.sql"),
    include_str!("../../migrations/0010_budget.sql"),
    include_str!("../../migrations/0011_roles.sql"),
    include_str!("../../migrations/0012_identity.sql"),
    include_str!("../../migrations/0013_objects.sql"),
    include_str!("../../migrations/0014_rules.sql"),
    include_str!("../../migrations/0015_party.sql"),
    include_str!("../../migrations/0016_cluster.sql"),
    include_str!("../../migrations/0017_accounts.sql"),
    include_str!("../../migrations/0018_dispatch.sql"),
    include_str!("../../migrations/0019_match_recovery.sql"),
    include_str!("../../migrations/0020_admission.sql"),
    include_str!("../../migrations/0021_assignment.sql"),
    include_str!("../../migrations/0022_arena_resume.sql"),
    include_str!("../../migrations/0023_team_game.sql"),
    include_str!("../../migrations/0024_competition.sql"),
    include_str!("../../migrations/0025_incidents.sql"),
];

#[derive(Debug)]
struct ApiError {
    status: u16,
    code: &'static str,
}
type ApiResult = Result<Value, ApiError>;
impl ApiError {
    fn new(status: u16, code: &'static str) -> Self {
        Self { status, code }
    }
    fn bad() -> Self {
        Self::new(400, "invalid_input")
    }
    fn forbidden() -> Self {
        Self::new(403, "forbidden")
    }
    fn missing() -> Self {
        Self::new(404, "not_found")
    }
    fn conflict() -> Self {
        Self::new(409, "conflict")
    }
    fn unavailable() -> Self {
        Self::new(503, "unavailable")
    }
}
impl From<tokio_postgres::Error> for ApiError {
    fn from(e: tokio_postgres::Error) -> Self {
        match e.code() {
            Some(
                &SqlState::UNIQUE_VIOLATION
                | &SqlState::T_R_SERIALIZATION_FAILURE
                | &SqlState::T_R_DEADLOCK_DETECTED,
            ) => Self::conflict(),
            Some(&SqlState::FOREIGN_KEY_VIOLATION) => Self::missing(),
            Some(
                &SqlState::CHECK_VIOLATION
                | &SqlState::UNTRANSLATABLE_CHARACTER
                | &SqlState::CHARACTER_NOT_IN_REPERTOIRE,
            ) => Self::bad(),
            _ => Self::unavailable(),
        }
    }
}

fn decode<T: DeserializeOwned>(v: Value) -> Result<T, ApiError> {
    if !v.is_object() {
        return Err(ApiError::bad());
    }
    serde_json::from_value(v).map_err(|_| ApiError::bad())
}

struct Window {
    start: Instant,
    count: usize,
}
impl Window {
    fn take(&mut self) -> bool {
        if self.start.elapsed() >= Duration::from_secs(60) {
            self.start = Instant::now();
            self.count = 0;
        }
        if self.count >= 120 {
            return false;
        }
        self.count += 1;
        true
    }
}

#[derive(Clone)]
pub struct Api {
    pub(crate) arena_resume: Option<bool>,
    lobby_rooms: lobby_room::Rooms,
    pool: Pool,
    cluster: Option<cluster::Config>,
    node: Arc<str>,
    admin_hash: Option<[u8; 32]>,
    login_attempts: Arc<Mutex<Window>>,
    inbox: tokio::sync::watch::Sender<()>,
    waiters: Arc<tokio::sync::Semaphore>,
}

fn configured(dsn: &str, migrate: bool, admin: Option<&str>) -> Result<Api, &'static str> {
    let admin_hash = match admin {
        Some(key)
            if (32..=128).contains(&key.len())
                && key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') =>
        {
            Some(Sha256::digest(key).into())
        }
        Some(_) => return Err("invalid administrator credential"),
        None => None,
    };
    let config = dsn
        .parse::<Config>()
        .map_err(|_| "invalid database configuration")?;
    if config.get_dbname().is_none() || config.get_hosts().is_empty() {
        return Err("database host and name required");
    }
    let pool = Pool::builder(Manager::new(config, NoTls))
        .max_size(8)
        .build()
        .map_err(|_| "database pool setup failed")?;
    // Never reuse an operator label as the identity of a process incarnation.
    let mut nonce = [0; 16];
    getrandom::fill(&mut nonce).map_err(|_| "node identity unavailable")?;
    let nonce = u128::from_be_bytes(nonce);
    let api = Api {
        arena_resume: None,
        lobby_rooms: Default::default(),
        pool,
        cluster: if migrate {
            None
        } else {
            cluster::Config::from_env()?
        },
        node: format!("{nonce:032x}").into(),
        admin_hash,
        inbox: tokio::sync::watch::channel(()).0,
        waiters: Arc::new(tokio::sync::Semaphore::new(32)),
        login_attempts: Arc::new(Mutex::new(Window {
            start: Instant::now(),
            count: 0,
        })),
    };
    Ok(api)
}

// Check the same settings and game versions as startup without registering a
// replacement worker. Even a valid node name may already own live matches.
pub(crate) async fn diagnose(dsn: &str, admin: Option<&str>) -> Result<i32, &'static str> {
    let api = configured(dsn, false, admin)?;
    let unavailable = "database unavailable, check KELDRYON_DATABASE_URL and PostgreSQL";
    let missing = "schema behind, back up first then run keldryon migrate";
    let incompatible = "unexpected schema, check the matching binary and backup";
    let inspect = async {
        let mut conn = api.pool.get().await.map_err(|_| unavailable)?;
        let tx = conn
            .build_transaction()
            .read_only(true)
            .start()
            .await
            .map_err(|_| unavailable)?;
        let version: i32 = tx
            .query_one("SELECT current_setting('server_version_num')::int", &[])
            .await
            .map_err(|_| unavailable)?
            .try_get(0)
            .map_err(|_| unavailable)?;
        let rows = tx
            .query(
                "SELECT version FROM keldryon.schema_migrations ORDER BY version",
                &[],
            )
            .await
            .map_err(|e| match e.code() {
                Some(&SqlState::UNDEFINED_TABLE | &SqlState::INVALID_SCHEMA_NAME) => missing,
                _ => unavailable,
            })?;
        if rows.len() > MIGRATIONS.len()
            || rows
                .iter()
                .enumerate()
                .any(|(i, row)| row.try_get::<_, i32>(0).ok() != Some(i as i32 + 1))
        {
            return Err(incompatible);
        }
        if rows.len() < MIGRATIONS.len() {
            return Err(missing);
        }
        dispatch::check_versions(&tx)
            .await
            .map_err(|_| incompatible)?;
        team::check_versions(&tx).await.map_err(|_| incompatible)?;
        tx.rollback().await.map_err(|_| unavailable)?;
        Ok(version)
    };
    timeout(Duration::from_secs(5), inspect)
        .await
        .map_err(|_| unavailable)?
}

pub async fn setup(dsn: &str, migrate: bool, admin: Option<&str>) -> Result<Api, &'static str> {
    let api = configured(dsn, migrate, admin)?;
    timeout(Duration::from_secs(15), api.prepare(migrate))
        .await
        .map_err(|_| "database startup timed out")?
        .map_err(
            |_| "database unavailable or incompatible schema, check configuration and migrations",
        )?;
    Ok(api)
}

impl Api {
    pub(crate) async fn relinquish(&self) {
        let release = async {
            let mut conn = self.pool.get().await.map_err(|_| ApiError::unavailable())?;
            let tx = conn.transaction().await?;
            tx.batch_execute(
                "SET LOCAL statement_timeout='600ms';
                 SET LOCAL idle_in_transaction_session_timeout='1s'",
            )
            .await?;
            lease::release(&tx, &self.node).await?;
            tx.commit().await.map_err(ApiError::from)
        };
        // Unavailable database or a stalled transaction falls back to lease expiry.
        if !matches!(
            timeout(Duration::from_millis(800), release).await,
            Ok(Ok(()))
        ) {
            eprintln!(r#"{{"event":"lease_release_deferred"}}"#);
        }
    }

    async fn prepare(&self, migrate: bool) -> Result<(), ApiError> {
        let mut conn = self.pool.get().await.map_err(|_| ApiError::unavailable())?;
        let tx = conn.transaction().await?;
        if migrate {
            tx.batch_execute("SET LOCAL lock_timeout='4s'; SELECT pg_advisory_xact_lock(384271,1)")
                .await?;
            for sql in MIGRATIONS {
                tx.batch_execute(sql).await?;
            }
        }
        let versions = tx
            .query(
                "SELECT version FROM keldryon.schema_migrations ORDER BY version",
                &[],
            )
            .await?;
        if versions.len() != MIGRATIONS.len() {
            return Err(ApiError::unavailable());
        }
        for (i, row) in versions.iter().enumerate() {
            if row.try_get::<_, i32>(0)? != i as i32 + 1 {
                return Err(ApiError::unavailable());
            }
        }
        dispatch::check_versions(&tx).await?;
        team::check_versions(&tx).await?;
        if let Some(config) = &self.cluster {
            cluster::register(&tx, &self.node, config).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    async fn call(&self, op: &str, token: Option<&str>, input: Value) -> ApiResult {
        if !input.is_object() {
            return Err(ApiError::bad());
        }
        if op == "notification.wait" {
            return self.wait_inbox(token, input).await;
        }
        let is_admin = op.starts_with("admin.");
        let admin_digest = if is_admin {
            let key = self
                .admin_hash
                .ok_or_else(|| ApiError::new(403, "admin_disabled"))?;
            let supplied = Sha256::digest(token.unwrap_or_default());
            Some((bool::from(key.ct_eq(&supplied)), supplied))
        } else {
            None
        };
        if crate::admission::login(op)
            && !self
                .login_attempts
                .lock()
                .map_err(|_| ApiError::unavailable())?
                .take()
        {
            return Err(ApiError::new(429, "rate_limited"));
        }
        let wait = crate::metrics::POOL.start();
        let mut conn = self.pool.get().await.map_err(|_| ApiError::unavailable())?;
        drop(wait);
        let tx = conn.transaction().await?;
        // A suspended writer cannot run Tokio deadlines. Let PostgreSQL roll
        // back an abandoned transaction even while its TCP connection survives.
        tx.batch_execute(
            "SET LOCAL statement_timeout='2500ms';
             SET LOCAL lock_timeout='1500ms';
             SET LOCAL idle_in_transaction_session_timeout='1s'",
        )
        .await?;
        let result = if let Some((owner, digest)) = admin_digest {
            let staff = admin::authenticate(&tx, owner, &digest).await?;
            let tracked = incidents::tracked(op);
            if tracked {
                tx.batch_execute("SAVEPOINT operation").await?;
            }
            let mut target_role = None;
            let result = admin::handle(&tx, op, input, &staff, &self.node, &mut target_role).await;
            if tracked {
                // Commit a refusal without committing any partial business changes.
                if result.is_err() {
                    tx.batch_execute("ROLLBACK TO SAVEPOINT operation").await?;
                }
                incidents::record(&tx, op, &staff.role, target_role, &result).await?;
                if let Err(error) = result {
                    tx.commit().await?;
                    return Err(error);
                }
            }
            result?
        } else if op.starts_with("server.") {
            dispatch::server(&tx, op, input, token, &self.node).await?
        } else if op.starts_with("auth.") {
            auth::handle(&tx, token, op, input).await?
        } else if op.starts_with("spectator.") {
            spectator::handle(&tx, token, op, input).await?
        } else {
            let actor = auth::authenticate(&tx, token).await?;
            match op.split_once('.').map(|pair| pair.0) {
                Some("profile" | "object") => data::handle(&tx, actor, op, input).await?,
                Some("wallet" | "leaderboard" | "inventory") => {
                    economy::handle(&tx, actor, op, input).await?
                }
                _ if matches!(op, "arena.ticket" | "match.revision") => {
                    dispatch::player(&tx, actor, op, input).await?
                }
                Some("queue" | "match") => game::handle(&tx, actor, op, input, &self.node).await?,
                Some("season") => season::handle(&tx, op, input).await?,
                Some("team") => team::handle(&tx, actor, op, input, &self.node).await?,
                Some("tournament") => tournament::handle(&tx, actor, op, input, &self.node).await?,
                Some("party") => party::handle(&tx, actor, op, input).await?,
                Some("lobby") => lobby::handle(&tx, actor, op, input, &self.node).await?,
                Some("friend" | "group" | "chat" | "notification") => {
                    social::handle(&tx, actor, op, input).await?
                }
                _ => return Err(ApiError::missing()),
            }
        };
        tx.commit().await?;
        if matches!(
            op,
            "friend.request"
                | "friend.accept"
                | "group.invite"
                | "group.accept"
                | "group.kick"
                | "group.disband"
                | "admin.revoke"
                | "admin.access"
                | "auth.rotate"
                | "auth.rotate_confirm"
                | "auth.logout"
                | "auth.revoke"
                | "auth.unlink"
        ) {
            self.inbox.send_replace(());
        }
        Ok(result)
    }

    // Quota is charged separately from the game transaction. An RPC error
    // or lost response still consumes admission, without holding the shared
    // counter lock during a turn or a long-poll. This grants no access.
    async fn admit(&self, op: &str, token: Option<&str>) -> Result<(), ApiError> {
        let mut conn = self.pool.get().await.map_err(|_| ApiError::unavailable())?;
        let tx = conn.transaction().await?;
        tx.batch_execute(
            "SET LOCAL statement_timeout='2500ms';
             SET LOCAL lock_timeout='1500ms';
             SET LOCAL idle_in_transaction_session_timeout='1s'",
        )
        .await?;
        let digest = token.map(|t| Sha256::digest(t).to_vec());
        let row = tx
            .query_one(
                "SELECT CASE WHEN NOT keldryon.take_request(-1,6000) THEN false
                WHEN $1 THEN keldryon.take_request(-2,120)
                ELSE COALESCE((SELECT keldryon.take_request(account_id,240)
                    FROM keldryon.sessions
                    WHERE token_hash=$2 AND expires_at>statement_timestamp()),true)
             END",
                &[&crate::admission::login(op), &digest],
            )
            .await?;
        tx.commit().await?;
        if !row.try_get::<_, bool>(0)? {
            return Err(ApiError::new(429, "rate_limited"));
        }
        Ok(())
    }

    async fn rpc(&self, req: Request<Incoming>, limited: bool) -> ApiResult {
        let (parts, body) = req.into_parts();
        let op = parts
            .uri
            .path()
            .strip_prefix("/v1/rpc/")
            .ok_or_else(ApiError::missing)?;
        if parts.uri.query().is_some()
            || op.len() > 64
            || parts.headers.get_all(header::CONTENT_TYPE).iter().count() > 1
            || parts.headers.get_all(header::AUTHORIZATION).iter().count() > 1
        {
            return Err(ApiError::bad());
        }
        if !parts
            .headers
            .get(header::CONTENT_TYPE)
            .and_then(|s| s.to_str().ok())
            .is_some_and(|s| {
                s.split(';')
                    .next()
                    .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("application/json"))
            })
        {
            return Err(ApiError::new(415, "json_required"));
        }
        let token = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|s| s.to_str().ok())
            .and_then(|s| s.strip_prefix("Bearer "));
        let body = Limited::new(body, 16384)
            .collect()
            .await
            .map_err(|_| ApiError::new(413, "too_large"))?
            .to_bytes();
        let input = serde_json::from_slice(&body).map_err(|_| ApiError::bad())?;
        if limited {
            self.admit(op, token).await?;
        }
        self.call(op, token, input).await
    }
}

fn reply(result: ApiResult) -> Reply {
    let (status, value) = match result {
        Ok(v) => (StatusCode::OK, v),
        Err(e) => (
            StatusCode::from_u16(e.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
            json!({"error":e.code}),
        ),
    };
    let mut r = response(status, value.to_string());
    if status == StatusCode::TOO_MANY_REQUESTS && value["error"] == "rate_limited" {
        r.headers_mut()
            .insert(header::RETRY_AFTER, header::HeaderValue::from_static("60"));
    }
    r.headers_mut().insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static("application/json"),
    );
    r
}

pub(crate) async fn metrics(
    api: Option<&Api>,
    headers: &hyper::HeaderMap,
    hub: &crate::rooms::Hub,
) -> Reply {
    let Some((api, expected)) = api.and_then(|api| api.admin_hash.map(|key| (api, key))) else {
        return response(StatusCode::NOT_FOUND, "not_found");
    };
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let valid = values
        .next()
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .is_some_and(|key| bool::from(expected.ct_eq(&Sha256::digest(key))));
    if !crate::console::local_request(headers) || !valid || values.next().is_some() {
        return reply(Err(ApiError::forbidden()));
    }
    let mut snapshot = crate::metrics::snapshot();
    snapshot["relay"] = hub.state().occupancy();
    let status = api.pool.status();
    snapshot["pool_active"] = json!(status.size.saturating_sub(status.available));
    snapshot["pool_waiting"] = json!(status.waiting);
    // Do not queue an operator read in front of live work during saturation.
    if status.available == 0 && status.size == status.max_size {
        snapshot["project"] = Value::Null;
        return reply(Ok(snapshot));
    }
    snapshot["project"]=timeout(Duration::from_millis(500),async {
        let mut db=api.pool.get().await.ok()?;
        let tx=db.transaction().await.ok()?;
        tx.batch_execute("SET LOCAL statement_timeout='300ms'").await.ok()?;
        let row=tx.query_one("SELECT json_build_object(
            'waiting',(SELECT count(*) FROM keldryon.game_queue WHERE deadline>statement_timestamp())
                      + (SELECT coalesce(sum(team_size),0) FROM keldryon.team_queue WHERE deadline>statement_timestamp()),
            'playing',(SELECT count(*) FROM keldryon.match_state WHERE state='playing'),
            'epoch_changes',(SELECT coalesce(sum(epoch-1),0) FROM keldryon.match_leases))",&[]).await.ok()?;
        tx.commit().await.ok()?;
        row.try_get(0).ok()
    }).await.ok().flatten().unwrap_or(Value::Null);
    reply(Ok(snapshot))
}

pub async fn rpc(api: Option<&Api>, req: Request<Incoming>, limited: bool) -> Reply {
    if !crate::console::local_request(req.headers()) {
        return reply(Err(ApiError::forbidden()));
    }
    let Some(api) = api else {
        return reply(Err(ApiError::new(503, "database_disabled")));
    };
    let _timer = crate::metrics::RPC.start();
    let result = timeout(Duration::from_secs(4), api.rpc(req, limited))
        .await
        .unwrap_or_else(|_| Err(ApiError::unavailable()));
    if let Err(error) = &result {
        crate::metrics::ERRORS.bump();
        if error.status == 429 {
            crate::metrics::RATE_LIMITED.bump();
        }
    }
    reply(result)
}

pub async fn ready(api: Option<&Api>) -> Reply {
    if let Some(api) = api {
        let probe = async {
            let conn = api.pool.get().await.ok()?;
            if api.clustered() {
                conn.query_opt("SELECT 1 FROM keldryon.cluster_nodes WHERE node=$1 AND expires_at>statement_timestamp()", &[&&*api.node]).await.ok()??;
            } else {
                conn.simple_query("SELECT 1").await.ok()?;
            }
            Some(())
        };
        if !matches!(timeout(Duration::from_secs(1), probe).await, Ok(Some(_))) {
            return reply(Err(ApiError::unavailable()));
        }
    }
    response(StatusCode::OK, "ok\n")
}
