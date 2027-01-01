//! The process owner can issue narrower, revocable credentials independent of players.
use super::{ApiError, ApiResult, decode};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_postgres::Transaction;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    #[serde(default)]
    prefix: String,
    #[serde(default)]
    after: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Player {
    id: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Access {
    id: i64,
    disabled: bool,
}

async fn overview(tx: &Transaction<'_>) -> ApiResult {
    let row = tx.query_one(
        "SELECT json_build_object(
           'accounts', (SELECT count(*) FROM keldryon.accounts),
           'disabled', (SELECT count(*) FROM keldryon.accounts WHERE disabled),
           'sessions', (SELECT count(*) FROM keldryon.sessions WHERE expires_at > statement_timestamp()),
           'waiting', (SELECT count(*) FROM keldryon.game_queue WHERE deadline > statement_timestamp())
                      + (SELECT coalesce(sum(team_size),0) FROM keldryon.team_queue WHERE deadline > statement_timestamp()),
           'playing', (SELECT count(*) FROM keldryon.match_state WHERE state='playing'),
           'finished', (SELECT count(*) FROM keldryon.matches WHERE winner_id IS NOT NULL)
        )", &[]).await?;
    Ok(row.try_get(0)?)
}

async fn players(tx: &Transaction<'_>, page: Page) -> ApiResult {
    if !(0..=9_007_199_254_740_991).contains(&page.after)
        || page.prefix.len() > 32
        || !page
            .prefix
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    {
        return Err(ApiError::bad());
    }
    let rows = tx
        .query(
            "SELECT a.id, json_build_object(
           'id',a.id,'name',a.name,'disabled',a.disabled,
           'created_at',floor(extract(epoch FROM a.created_at))::bigint,
           'sessions',(SELECT count(*) FROM keldryon.sessions s
             WHERE s.account_id=a.id AND s.expires_at > statement_timestamp()))
         FROM keldryon.accounts a WHERE a.id > $1 AND starts_with(a.name, $2)
         ORDER BY a.id LIMIT 26",
            &[&page.after, &page.prefix],
        )
        .await?;
    let mut players = Vec::new();
    for row in rows.iter().take(25) {
        players.push(row.try_get::<_, Value>(1)?);
    }
    let next = if rows.len() > 25 {
        Some(rows[24].try_get::<_, i64>(0)?)
    } else {
        None
    };
    Ok(json!({"players":players,"next":next}))
}

fn check_id(id: i64) -> Result<(), ApiError> {
    if (1..=9_007_199_254_740_991).contains(&id) {
        Ok(())
    } else {
        Err(ApiError::bad())
    }
}

async fn sessions(tx: &Transaction<'_>, id: i64) -> ApiResult {
    check_id(id)?;
    let row=tx.query_opt(
        "SELECT coalesce((SELECT json_agg(json_build_object(
            'id',id,'created_at',floor(extract(epoch FROM created_at))::bigint,
            'expires_at',floor(extract(epoch FROM expires_at))::bigint) ORDER BY id DESC)
         FROM keldryon.sessions WHERE account_id=$1 AND expires_at>statement_timestamp()), '[]'::json)
         FROM keldryon.accounts WHERE id=$1", &[&id]).await?.ok_or_else(ApiError::missing)?;
    Ok(json!({"sessions": row.try_get::<_, Value>(0)?}))
}

async fn change(tx: &Transaction<'_>, id: i64, disable: Option<bool>) -> ApiResult {
    check_id(id)?;
    // Serialize against login and rotation. A successful disable also drains active requests.
    let previous: bool = tx
        .query_opt(
            "SELECT disabled FROM keldryon.accounts WHERE id=$1 FOR UPDATE",
            &[&id],
        )
        .await?
        .ok_or_else(ApiError::missing)?
        .try_get(0)?;
    let action = match disable {
        Some(value) if value == previous => return Ok(json!({"disabled":value,"revoked":0})),
        Some(value) => {
            tx.execute(
                "UPDATE keldryon.accounts SET disabled=$2 WHERE id=$1",
                &[&id, &value],
            )
            .await?;
            if value {
                tx.execute(
                    "DELETE FROM keldryon.game_queue WHERE account_id=$1",
                    &[&id],
                )
                .await?;
                super::party::remove(tx, id).await?;
                "disable"
            } else {
                "enable"
            }
        }
        None => "revoke",
    };
    let revoked = if disable == Some(false) {
        0
    } else {
        tx.execute("DELETE FROM keldryon.sessions WHERE account_id=$1", &[&id])
            .await? as i64
    };
    tx.execute(
        "INSERT INTO keldryon.admin_events(action, account_id, revoked) VALUES ($1, $2, $3)",
        &[&action, &id, &revoked],
    )
    .await?;
    Ok(match disable {
        Some(value) => json!({"disabled":value,"revoked":revoked}),
        None => json!({"revoked":revoked}),
    })
}

async fn audit(tx: &Transaction<'_>) -> ApiResult {
    let rows = tx
        .query(
            "SELECT json_build_object('id',id,'action',action,'account_id',account_id,
         'created_at',floor(extract(epoch FROM created_at))::bigint,'revoked',revoked)
         FROM keldryon.admin_events ORDER BY id DESC LIMIT 50",
            &[],
        )
        .await?;
    let events: Vec<Value> = rows
        .iter()
        .map(|r| r.try_get(0))
        .collect::<Result<_, _>>()?;
    Ok(json!({"events": events}))
}

pub(super) async fn handle(
    tx: &Transaction<'_>,
    op: &str,
    input: Value,
    staff: &Staff,
    node: &str,
    target_role: &mut Option<String>,
) -> ApiResult {
    if !staff.permits(op) {
        return Err(ApiError::forbidden());
    }
    match op {
        "admin.incidents" => super::incidents::page(tx, input).await,
        "admin.budget" | "admin.limit" | "admin.reserve" | "admin.quote" | "admin.statement" => {
            super::budget::handle(tx, op, input).await
        }
        "admin.nodes" | "admin.drain" => super::cluster::handle(tx, op, input).await,
        "admin.identity_proof" => super::auth::identity_proof(tx, input).await,
        "admin.rule" | "admin.allocate" | "admin.assign" | "admin.assignment" => {
            super::dispatch::manage(tx, op, input, node).await
        }
        "admin.me" => {
            decode::<Empty>(input)?;
            Ok(json!({"id":staff.id,"role":staff.role}))
        }
        "admin.grant" => {
            let request: Grant = decode(input)?;
            let response = grant(tx, &request).await?;
            *target_role = Some(request.role);
            Ok(response)
        }
        "admin.staff" => {
            decode::<Empty>(input)?;
            let rows = tx
                .query(
                    "SELECT json_build_object('id',id,'role',role,
                    'created_at',floor(extract(epoch FROM created_at))::bigint)
                 FROM keldryon.staff ORDER BY id DESC",
                    &[],
                )
                .await?;
            let staff: Vec<Value> = rows
                .iter()
                .map(|r| r.try_get(0))
                .collect::<Result<_, _>>()?;
            Ok(json!({"staff":staff}))
        }
        "admin.revoke_staff" => {
            let id = decode::<Player>(input)?.id;
            check_id(id)?;
            *target_role = tx
                .query_opt(
                    "DELETE FROM keldryon.staff WHERE id=$1 RETURNING role",
                    &[&id],
                )
                .await?
                .map(|row| row.try_get(0))
                .transpose()?;
            Ok(json!({"changed":target_role.is_some()}))
        }
        "admin.reports" => {
            decode::<Empty>(input)?;
            let rows = tx
                .query(
                    "SELECT json_build_object('message_id',r.message_id,'sender_id',m.sender_id,
                    'created_at',floor(extract(epoch FROM r.created_at))::bigint,'text',m.body)
                 FROM keldryon.chat_reports r JOIN keldryon.group_messages m ON m.id=r.message_id
                 WHERE r.status='pending' ORDER BY r.created_at,r.message_id LIMIT 25",
                    &[],
                )
                .await?;
            let reports: Vec<Value> = rows
                .iter()
                .map(|r| r.try_get(0))
                .collect::<Result<_, _>>()?;
            Ok(json!({"reports":reports}))
        }
        "admin.resolve" => resolve(tx, decode(input)?).await,
        "admin.overview" | "admin.audit" => {
            decode::<Empty>(input)?;
            if op == "admin.audit" {
                audit(tx).await
            } else {
                overview(tx).await
            }
        }
        "admin.players" => players(tx, decode(input)?).await,
        "admin.sessions" => sessions(tx, decode::<Player>(input)?.id).await,
        "admin.access" => {
            let Access { id, disabled } = decode(input)?;
            change(tx, id, Some(disabled)).await
        }
        "admin.revoke" => change(tx, decode::<Player>(input)?.id, None).await,
        _ => Err(ApiError::missing()),
    }
}

pub(super) struct Staff {
    id: Option<i64>,
    pub(super) role: String,
}

impl Staff {
    fn permits(&self, op: &str) -> bool {
        let role = self.role.as_str();
        if role == "owner" {
            return true;
        }
        match op {
            "admin.me" | "admin.overview" | "admin.players" | "admin.sessions" | "admin.audit"
            | "admin.budget" | "admin.quote" => matches!(role, "operator" | "support"),
            "admin.revoke" | "admin.reports" | "admin.resolve" | "admin.incidents" => {
                role == "operator"
            }
            "admin.allocate" | "admin.assign" | "admin.assignment" => role == "dispatcher",
            "admin.identity_proof" => role == "identity",
            _ => false,
        }
    }
}

pub(super) async fn authenticate(
    tx: &Transaction<'_>,
    owner: bool,
    digest: &[u8],
) -> Result<Staff, ApiError> {
    if owner {
        return Ok(Staff {
            id: None,
            role: "owner".into(),
        });
    }
    // Hold the grant until commit. Revocation drains in-flight work and a waiter
    // behind a committed deletion cannot authenticate using the old digest.
    let row = tx
        .query_opt(
            "SELECT id, role FROM keldryon.staff WHERE token_hash=$1 FOR SHARE",
            &[&digest],
        )
        .await?
        .ok_or_else(|| ApiError::new(401, "unauthorized"))?;
    Ok(Staff {
        id: Some(row.try_get("id")?),
        role: row.try_get("role")?,
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Grant {
    role: String,
}

async fn grant(tx: &Transaction<'_>, grant: &Grant) -> ApiResult {
    use sha2::{Digest, Sha256};
    if !matches!(
        grant.role.as_str(),
        "operator" | "support" | "dispatcher" | "identity"
    ) {
        return Err(ApiError::bad());
    }
    let token = format!("staff_{}", super::auth::credential()?);
    let digest = Sha256::digest(&token).to_vec();
    // Serialize the active credential quota across owner consoles.
    tx.batch_execute("LOCK TABLE keldryon.staff IN SHARE ROW EXCLUSIVE MODE")
        .await?;
    let id: i64 = tx
        .query_opt(
            "INSERT INTO keldryon.staff(role,token_hash) SELECT $1,$2
         WHERE (SELECT count(*) FROM keldryon.staff)<64 RETURNING id",
            &[&grant.role, &digest],
        )
        .await?
        .ok_or_else(ApiError::conflict)?
        .try_get(0)?;
    Ok(json!({"id":id, "role":grant.role, "token":token}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Resolve {
    message_id: i64,
    decision: String,
}

async fn resolve(tx: &Transaction<'_>, case: Resolve) -> ApiResult {
    check_id(case.message_id)?;
    let status = match case.decision.as_str() {
        "remove" => "removed",
        "dismiss" => "dismissed",
        _ => return Err(ApiError::bad()),
    };
    tx.batch_execute("SELECT pg_advisory_xact_lock(384271,7)")
        .await?;
    let old: String = tx
        .query_opt(
            "SELECT status FROM keldryon.chat_reports WHERE message_id=$1",
            &[&case.message_id],
        )
        .await?
        .ok_or_else(ApiError::missing)?
        .try_get(0)?;
    if old == status {
        return Ok(json!({"changed":false}));
    }
    if old != "pending" {
        return Err(ApiError::conflict());
    }
    tx.execute(
        "UPDATE keldryon.chat_reports SET status=$2 WHERE message_id=$1",
        &[&case.message_id, &status],
    )
    .await?;
    if status == "removed" {
        tx.execute(
            "UPDATE keldryon.group_messages SET body='[removed]' WHERE id=$1",
            &[&case.message_id],
        )
        .await?;
    }
    Ok(json!({"changed":true}))
}
