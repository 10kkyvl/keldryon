mod identity;
mod studio;

pub(super) use studio::identity_proof;

use super::{ApiError, ApiResult, decode};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio_postgres::{Transaction, types::Type};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Register {
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Login {
    name: String,
    secret: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rotate {
    secret: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Revoke {
    id: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

struct Session {
    account_id: i64,
    name: String,
    id: i64,
}

fn unauthorized() -> ApiError {
    ApiError::new(401, "unauthorized")
}

fn check_name(name: &str) -> Result<(), ApiError> {
    if (3..=32).contains(&name.len())
        && name.as_bytes()[0].is_ascii_lowercase()
        && name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
    {
        Ok(())
    } else {
        Err(ApiError::bad())
    }
}

pub(super) fn credential() -> Result<String, ApiError> {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|_| ApiError::new(503, "unavailable"))?;
    let mut result = String::with_capacity(64);
    for byte in bytes {
        result.push(HEX[usize::from(byte >> 4)] as char);
        result.push(HEX[usize::from(byte & 15)] as char);
    }
    Ok(result)
}

fn hash(value: &str) -> Vec<u8> {
    Sha256::digest(value.as_bytes()).to_vec()
}

async fn session(
    tx: &Transaction<'_>,
    token: Option<&str>,
    exclusive: bool,
) -> Result<Session, ApiError> {
    let digest = hash(token.ok_or_else(unauthorized)?);
    // Lock the account first. Ordinary requests may still take NO KEY UPDATE for quotas.
    let query = if exclusive {
        "SELECT id, name FROM keldryon.accounts WHERE NOT disabled AND id =
         (SELECT account_id FROM keldryon.sessions WHERE token_hash = $1) FOR UPDATE"
    } else {
        "SELECT id, name FROM keldryon.accounts WHERE NOT disabled AND id =
         (SELECT account_id FROM keldryon.sessions WHERE token_hash = $1) FOR KEY SHARE"
    };
    let account = tx
        .query_typed_opt(query, &[(&digest, Type::BYTEA)])
        .await?
        .ok_or_else(unauthorized)?;
    let account_id = account.try_get("id")?;
    // A revocation can commit while we wait. Check again in a fresh READ COMMITTED snapshot.
    let row = tx
        .query_typed_opt(
            "SELECT id FROM keldryon.sessions
         WHERE account_id = $1 AND token_hash = $2 AND expires_at > clock_timestamp()",
            &[(&account_id, Type::INT8), (&digest, Type::BYTEA)],
        )
        .await?
        .ok_or_else(unauthorized)?;
    Ok(Session {
        account_id,
        name: account.try_get("name")?,
        id: row.try_get("id")?,
    })
}

// Reuse the session ID from the post-lock check instead of a third round trip.
pub(super) async fn seat_identity(
    tx: &Transaction<'_>,
    token: &str,
) -> Result<(i64, i64), ApiError> {
    let live = session(tx, Some(token), false).await?;
    Ok((live.account_id, live.id))
}

pub(super) async fn authenticate(
    tx: &Transaction<'_>,
    token: Option<&str>,
) -> Result<i64, ApiError> {
    Ok(session(tx, token, false).await?.account_id)
}

// Called only after locking the account. A rotation may have changed the secret.
async fn verify_secret(tx: &Transaction<'_>, id: i64, secret: &str) -> Result<(), ApiError> {
    tx.query_opt(
        "SELECT 1 FROM keldryon.account_secrets WHERE account_id = $1 AND secret_hash = $2",
        &[&id, &hash(secret)],
    )
    .await?
    .ok_or_else(unauthorized)?;
    Ok(())
}

async fn issue(tx: &Transaction<'_>, id: i64, name: &str, identity_id: Option<i64>) -> ApiResult {
    let token = credential()?;
    // Keep the newest seven live sessions before inserting the eighth.
    tx.execute(
        "DELETE FROM keldryon.sessions WHERE account_id = $1 AND id NOT IN (
             SELECT id FROM keldryon.sessions
             WHERE account_id = $1 AND expires_at > statement_timestamp()
             ORDER BY id DESC LIMIT 7
         )",
        &[&id],
    )
    .await?;
    tx.execute(
        "INSERT INTO keldryon.sessions(account_id, token_hash, identity_id) VALUES($1, $2, $3)",
        &[&id, &hash(&token), &identity_id],
    )
    .await?;
    Ok(json!({"id": id, "name": name, "token": token}))
}

async fn replace_secret(tx: &Transaction<'_>, id: i64, name: &str, secret: &str) -> ApiResult {
    tx.execute(
        "INSERT INTO keldryon.account_secrets(account_id, secret_hash) VALUES($1, $2)
         ON CONFLICT(account_id) DO UPDATE SET secret_hash = EXCLUDED.secret_hash",
        &[&id, &hash(secret)],
    )
    .await?;
    tx.execute(
        "DELETE FROM keldryon.sessions WHERE account_id = $1",
        &[&id],
    )
    .await?;
    issue(tx, id, name, None).await
}

async fn new_secret(tx: &Transaction<'_>, id: i64, name: &str) -> ApiResult {
    let secret = credential()?;
    let mut result = replace_secret(tx, id, name, &secret).await?;
    result["secret"] = Value::String(secret);
    Ok(result)
}

// All rotation paths hold the account FOR UPDATE. Never overwrite a live proposal.
async fn begin_rotation(tx: &Transaction<'_>, current: &Session) -> ApiResult {
    let secret = credential()?;
    let row = tx
        .query_one(
            "INSERT INTO keldryon.secret_rotations(account_id, session_id, secret_hash)
         VALUES ($1, $2, $3) RETURNING floor(extract(epoch FROM expires_at))::bigint",
            &[&current.account_id, &current.id, &hash(&secret)],
        )
        .await?;
    let expires_at: i64 = row.try_get(0)?;
    Ok(
        json!({"id":current.account_id, "name":current.name, "secret":secret, "expires_at":expires_at}),
    )
}

async fn confirm_rotation(tx: &Transaction<'_>, current: &Session, secret: &str) -> ApiResult {
    tx.query_opt(
        "DELETE FROM keldryon.secret_rotations
         WHERE account_id = $1 AND session_id = $2 AND secret_hash = $3
           AND expires_at > clock_timestamp() RETURNING account_id",
        &[&current.account_id, &current.id, &hash(secret)],
    )
    .await?
    .ok_or_else(unauthorized)?;
    replace_secret(tx, current.account_id, &current.name, secret).await
}

async fn list(tx: &Transaction<'_>, current: &Session) -> ApiResult {
    let rows = tx
        .query(
            "SELECT id, floor(extract(epoch FROM created_at))::bigint AS created,
                    floor(extract(epoch FROM expires_at))::bigint AS expires
         FROM keldryon.sessions WHERE account_id = $1 AND expires_at > statement_timestamp()
         ORDER BY id DESC",
            &[&current.account_id],
        )
        .await?;
    let mut sessions = Vec::with_capacity(rows.len());
    for row in rows {
        let id: i64 = row.try_get("id")?;
        let created: i64 = row.try_get("created")?;
        let expires: i64 = row.try_get("expires")?;
        sessions.push(json!({"id": id, "current": id == current.id, "created_at": created, "expires_at": expires}));
    }
    Ok(json!({"sessions": sessions}))
}

pub(super) async fn handle(
    tx: &Transaction<'_>,
    token: Option<&str>,
    op: &str,
    input: Value,
) -> ApiResult {
    match op {
        "auth.register" => {
            let Register { name } = decode(input)?;
            check_name(&name)?;
            let row = tx
                .query_one(
                    "INSERT INTO keldryon.accounts(name) VALUES ($1) RETURNING id",
                    &[&name],
                )
                .await?;
            new_secret(tx, row.try_get("id")?, &name).await
        }
        "auth.login" => {
            let Login { name, secret } = decode(input)?;
            check_name(&name)?;
            let row = tx
                .query_opt(
                    "SELECT id FROM keldryon.accounts WHERE name = $1 AND NOT disabled FOR UPDATE",
                    &[&name],
                )
                .await?
                .ok_or_else(unauthorized)?;
            let id = row.try_get("id")?;
            verify_secret(tx, id, &secret).await?;
            issue(tx, id, &name, None).await
        }
        "auth.login_external" | "auth.link" | "auth.unlink" | "auth.identities" => {
            identity::handle(tx, token, op, input).await
        }
        "auth.me" | "auth.sessions" => {
            let current = session(tx, token, false).await?;
            decode::<Empty>(input)?;
            if op == "auth.me" {
                Ok(json!({"id": current.account_id, "name": current.name}))
            } else {
                list(tx, &current).await
            }
        }
        "auth.revoke" | "auth.logout" => {
            let current = session(tx, token, true).await?;
            let id = if op == "auth.logout" {
                decode::<Empty>(input)?;
                current.id
            } else {
                let Revoke { id } = decode(input)?;
                if !(1..=9_007_199_254_740_991).contains(&id) {
                    return Err(ApiError::bad());
                }
                id
            };
            let count = tx
                .execute(
                    "DELETE FROM keldryon.sessions WHERE account_id = $1 AND id = $2",
                    &[&current.account_id, &id],
                )
                .await?;
            Ok(json!({"revoked": count == 1}))
        }
        "auth.rotate" | "auth.rotate_begin" | "auth.rotate_confirm" => {
            let current = session(tx, token, true).await?;
            let Rotate { secret } = decode(input)?;
            if op == "auth.rotate_confirm" {
                return confirm_rotation(tx, &current, &secret).await;
            }
            verify_secret(tx, current.account_id, &secret).await?;
            tx.execute(
                "DELETE FROM keldryon.secret_rotations r USING keldryon.sessions s
                 WHERE r.account_id = $1 AND s.id = r.session_id
                   AND least(r.expires_at, s.expires_at) <= statement_timestamp()",
                &[&current.account_id],
            )
            .await?;
            if op == "auth.rotate_begin" {
                return begin_rotation(tx, &current).await;
            }
            if tx
                .query_opt(
                    "SELECT 1 FROM keldryon.secret_rotations WHERE account_id = $1",
                    &[&current.account_id],
                )
                .await?
                .is_some()
            {
                return Err(ApiError::conflict());
            }
            new_secret(tx, current.account_id, &current.name).await
        }
        _ => Err(ApiError::missing()),
    }
}
