//! Private account lobbies. Session replacement does not change a reserved seat.
use super::{ApiError, ApiResult, decode};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_postgres::Transaction;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    capacity: i32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Lobby {
    lobby_id: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Invite {
    lobby_id: i64,
    account_id: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Start {
    lobby_id: i64,
    #[serde(default, deserialize_with = "present_region")]
    region: Option<String>,
}

// Omission selects the receiving worker's region. Explicit null is invalid.
fn present_region<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<String>, D::Error> {
    String::deserialize(input).map(Some)
}

fn lobby_id(input: Value) -> Result<i64, ApiError> {
    valid_id(decode::<Lobby>(input)?.lobby_id)
}

fn valid_id(id: i64) -> Result<i64, ApiError> {
    if (1..=9_007_199_254_740_991).contains(&id) {
        Ok(id)
    } else {
        Err(ApiError::bad())
    }
}

// Serialize seat allocation, succession and cleanup. Sample time only after
// acquiring the lock, in a fresh READ COMMITTED snapshot.
async fn prepare(tx: &Transaction<'_>) -> Result<(), ApiError> {
    tx.batch_execute("SELECT pg_advisory_xact_lock(384271, 6)")
        .await?;
    tx.batch_execute(
        "DELETE FROM keldryon.lobby_members m
         WHERE heartbeat_at <= statement_timestamp() - interval '90 seconds'
            OR EXISTS (SELECT 1 FROM keldryon.accounts a WHERE a.id = m.account_id AND a.disabled);
         DELETE FROM keldryon.lobbies l
         WHERE NOT EXISTS (SELECT 1 FROM keldryon.lobby_members m WHERE m.lobby_id = l.lobby_id);
         DELETE FROM keldryon.lobby_invites WHERE expires_at <= statement_timestamp()",
    )
    .await?;
    Ok(())
}

async fn current(tx: &Transaction<'_>, actor: i64) -> Result<Option<i64>, ApiError> {
    let row = tx
        .query_one(
            "SELECT (SELECT lobby_id FROM keldryon.lobby_members WHERE account_id = $1)",
            &[&actor],
        )
        .await?;
    Ok(row.try_get(0)?)
}

async fn seat(tx: &Transaction<'_>, actor: i64, lobby: i64) -> ApiResult {
    tx.execute(
        "INSERT INTO keldryon.lobby_members(account_id, lobby_id) VALUES ($1, $2)",
        &[&actor, &lobby],
    )
    .await?;
    Ok(json!({"lobby_id": lobby}))
}

async fn create(tx: &Transaction<'_>, actor: i64, capacity: i32) -> ApiResult {
    if !(2..=8).contains(&capacity) {
        return Err(ApiError::bad());
    }
    let row = tx
        .query_opt(
            "INSERT INTO keldryon.lobbies(capacity)
         SELECT $1::integer WHERE (SELECT count(*) FROM keldryon.lobbies) < 128
         RETURNING lobby_id",
            &[&capacity],
        )
        .await?
        .ok_or_else(ApiError::conflict)?;
    seat(tx, actor, row.try_get(0)?).await
}

async fn invite(tx: &Transaction<'_>, actor: i64, lobby: i64, target: i64) -> ApiResult {
    super::social::allowed(tx, actor, target).await?;
    tx.query_opt(
        "SELECT id FROM keldryon.accounts WHERE id = $1 AND NOT disabled FOR KEY SHARE",
        &[&target],
    )
    .await?
    .ok_or_else(ApiError::missing)?;
    let row = tx.query_one(
        "SELECT EXISTS (SELECT 1 FROM keldryon.lobby_invites WHERE lobby_id = $1 AND account_id = $2),
                (SELECT count(*) FROM keldryon.lobby_invites WHERE lobby_id = $1) < 16",
        &[&lobby, &target],
    ).await?;
    if row.try_get::<_, bool>(0)? {
        return Ok(json!({"invited": false}));
    }
    if !row.try_get::<_, bool>(1)? {
        return Err(ApiError::conflict());
    }
    tx.execute(
        "INSERT INTO keldryon.lobby_invites(lobby_id, owner_id, account_id) VALUES ($1, $2, $3)",
        &[&lobby, &actor, &target],
    )
    .await?;
    Ok(json!({"invited": true}))
}

async fn invitations(tx: &Transaction<'_>, actor: i64) -> ApiResult {
    let rows = tx
        .query(
            "SELECT lobby_id, owner_id, floor(extract(epoch FROM expires_at))::bigint
         FROM keldryon.lobby_invites WHERE account_id = $1 ORDER BY lobby_id",
            &[&actor],
        )
        .await?;
    let mut entries = Vec::with_capacity(rows.len());
    for row in rows {
        let lobby: i64 = row.try_get(0)?;
        let owner: i64 = row.try_get(1)?;
        let expires_at: i64 = row.try_get(2)?;
        entries.push(json!({"lobby_id": lobby, "owner_id": owner, "expires_at": expires_at}));
    }
    Ok(json!({"invitations": entries}))
}

async fn join(tx: &Transaction<'_>, actor: i64, lobby: i64) -> ApiResult {
    if current(tx, actor).await? == Some(lobby) {
        return Ok(json!({"lobby_id": lobby}));
    }
    // A capacity or membership conflict rolls back the invitation consumption.
    let row = tx
        .query_opt(
            "DELETE FROM keldryon.lobby_invites i USING keldryon.lobbies l
         WHERE i.lobby_id = l.lobby_id AND i.lobby_id = $1 AND i.account_id = $2
         RETURNING l.capacity > (SELECT count(*) FROM keldryon.lobby_members WHERE lobby_id = $1)",
            &[&lobby, &actor],
        )
        .await?
        .ok_or_else(ApiError::forbidden)?;
    if !row.try_get::<_, bool>(0)? {
        return Err(ApiError::conflict());
    }
    seat(tx, actor, lobby).await
}

enum Action<'a> {
    Get,
    Invite(i64),
    Start(Option<String>, &'a str),
}

async fn roster(tx: &Transaction<'_>, actor: i64, lobby: i64, action: Action<'_>) -> ApiResult {
    let rows = tx
        .query(
            "SELECT m.account_id, m.heartbeat_at > statement_timestamp() - interval '30 seconds',
                l.capacity
         FROM keldryon.lobby_members m JOIN keldryon.lobbies l USING (lobby_id)
         WHERE lobby_id = $1 ORDER BY m.seat",
            &[&lobby],
        )
        .await?;
    let first = rows.first().ok_or_else(ApiError::forbidden)?;
    let owner: i64 = first.try_get(0)?;
    let capacity: i32 = first.try_get(2)?;
    let mut members = Vec::with_capacity(rows.len());
    for row in rows {
        members.push((row.try_get::<_, i64>(0)?, row.try_get::<_, bool>(1)?));
    }
    let contains = |account| members.iter().any(|&(id, _)| id == account);
    match action {
        Action::Get => {
            if !contains(actor) {
                return Err(ApiError::forbidden());
            }
            let members: Vec<_> = members
                .into_iter()
                .map(|(id, present)| json!({"account_id": id, "present": present}))
                .collect();
            Ok(
                json!({"lobby_id": lobby, "capacity": capacity, "owner_id": owner, "members": members}),
            )
        }
        _ if owner != actor => Err(ApiError::forbidden()),
        Action::Invite(target) => {
            if actor == target {
                return Err(ApiError::bad());
            }
            if contains(target) {
                return Err(ApiError::conflict());
            }
            invite(tx, actor, lobby, target).await
        }
        Action::Start(region, node) => {
            let [(_, true), (opponent, true)] = members.as_slice() else {
                return Err(ApiError::conflict());
            };
            super::game::challenge(tx, actor, *opponent, lobby, region.as_deref(), node).await
        }
    }
}

async fn leave(tx: &Transaction<'_>, actor: i64, lobby: i64) -> ApiResult {
    let left = tx
        .execute(
            "DELETE FROM keldryon.lobby_members WHERE lobby_id = $1 AND account_id = $2",
            &[&lobby, &actor],
        )
        .await?;
    if left == 1 {
        tx.execute(
            "DELETE FROM keldryon.lobbies WHERE lobby_id = $1
             AND NOT EXISTS (SELECT 1 FROM keldryon.lobby_members WHERE lobby_id = $1)",
            &[&lobby],
        )
        .await?;
    }
    Ok(json!({"left": left == 1}))
}

pub(super) async fn handle(
    tx: &Transaction<'_>,
    actor: i64,
    op: &str,
    input: Value,
    node: &str,
) -> ApiResult {
    prepare(tx).await?;
    match op {
        "lobby.create" => create(tx, actor, decode::<Create>(input)?.capacity).await,
        "lobby.current" => {
            decode::<Empty>(input)?;
            let lobby = current(tx, actor).await?;
            Ok(json!({"lobby_id": lobby}))
        }
        "lobby.invitations" => {
            decode::<Empty>(input)?;
            invitations(tx, actor).await
        }
        "lobby.invite" => {
            let Invite {
                lobby_id,
                account_id,
            } = decode(input)?;
            roster(
                tx,
                actor,
                valid_id(lobby_id)?,
                Action::Invite(valid_id(account_id)?),
            )
            .await
        }
        "lobby.get" => roster(tx, actor, lobby_id(input)?, Action::Get).await,
        "lobby.start" => {
            let Start { lobby_id, region } = decode(input)?;
            roster(tx, actor, valid_id(lobby_id)?, Action::Start(region, node)).await
        }
        "lobby.join" => join(tx, actor, lobby_id(input)?).await,
        "lobby.leave" => leave(tx, actor, lobby_id(input)?).await,
        "lobby.heartbeat" => {
            let lobby = lobby_id(input)?;
            tx.query_opt(
                "UPDATE keldryon.lobby_members SET heartbeat_at = statement_timestamp()
                 WHERE lobby_id = $1 AND account_id = $2 RETURNING account_id",
                &[&lobby, &actor],
            )
            .await?
            .ok_or_else(ApiError::forbidden)?;
            Ok(json!({"present": true}))
        }
        _ => Err(ApiError::missing()),
    }
}
