//! Two short-lived viewing grants, independent of the roster, lease and rewards.
use super::{ApiError, ApiResult, auth, decode, game};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_postgres::Transaction;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Player {
    match_id: i64,
    player_id: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Get {
    match_id: i64,
}

async fn grant(
    tx: &Transaction<'_>,
    actor: i64,
    Player {
        match_id,
        player_id,
    }: Player,
    revoke: bool,
) -> ApiResult {
    game::check_id(match_id)?;
    game::check_id(player_id)?;
    game::lock(tx).await?;
    tx.query_opt(
        "SELECT 1 FROM keldryon.matches WHERE match_id=$1
         AND $2 IN (first_id,second_id) AND $3 NOT IN (first_id,second_id)",
        &[&match_id, &actor, &player_id],
    )
    .await?
    .ok_or_else(ApiError::missing)?;
    if revoke {
        let changed = tx
            .execute(
                "DELETE FROM keldryon.spectator_invites WHERE match_id=$1 AND account_id=$2",
                &[&match_id, &player_id],
            )
            .await?;
        return Ok(json!({"revoked":changed==1}));
    }
    tx.query_opt(
        "SELECT id FROM keldryon.accounts WHERE id=$1 AND NOT disabled FOR KEY SHARE",
        &[&player_id],
    )
    .await?
    .ok_or_else(ApiError::missing)?;
    tx.execute(
        "DELETE FROM keldryon.spectator_invites WHERE
           (match_id=$1 AND expires_at<=statement_timestamp()) OR
           (match_id,account_id) IN (SELECT match_id,account_id FROM keldryon.spectator_invites
            WHERE expires_at<=statement_timestamp() ORDER BY expires_at LIMIT 32)",
        &[&match_id],
    )
    .await?;
    let row = tx
        .query_opt(
            "INSERT INTO keldryon.spectator_invites AS i(match_id,account_id)
         SELECT $1,$2 FROM keldryon.match_state JOIN keldryon.match_rules USING(match_id)
         WHERE match_id=$1 AND ruleset='sparks' AND revision=1 AND state IN ('ready','playing')
           AND (SELECT count(*) FROM keldryon.spectator_invites
                WHERE match_id=$1 AND account_id<>$2 AND expires_at>statement_timestamp())<2
         ON CONFLICT (match_id,account_id) DO UPDATE SET expires_at=i.expires_at
         RETURNING (extract(epoch FROM expires_at)*1000)::bigint",
            &[&match_id, &player_id],
        )
        .await?
        .ok_or_else(ApiError::conflict)?;
    Ok(json!({"expires_at":row.try_get::<_,i64>(0)?}))
}

async fn view(tx: &Transaction<'_>, actor: i64, session: i64, Get { match_id }: Get) -> ApiResult {
    game::check_id(match_id)?;
    // Serialize the first claim with revocation. Check expiry in a fresh
    // statement after any row wait, even for an already-bound session.
    tx.query_opt(
        "SELECT 1 FROM keldryon.spectator_invites
         WHERE match_id=$1 AND account_id=$2 FOR UPDATE",
        &[&match_id, &actor],
    )
    .await?
    .ok_or_else(ApiError::missing)?;
    let row = tx
        .query_opt(
            "SELECT m.state,m.version,m.remaining,i.session_id IS NULL
         FROM keldryon.spectator_invites i JOIN keldryon.match_state m USING(match_id)
         JOIN keldryon.match_rules r USING(match_id)
         JOIN keldryon.sessions s ON s.id=$3 AND s.account_id=i.account_id
         WHERE i.match_id=$1 AND i.account_id=$2 AND (i.session_id IS NULL OR i.session_id=$3)
           AND i.expires_at>statement_timestamp() AND s.expires_at>statement_timestamp()
           AND r.ruleset='sparks' AND r.revision=1
           AND (m.state IN ('ready','playing') OR (m.state='finished' AND i.session_id=$3))",
            &[&match_id, &actor, &session],
        )
        .await?
        .ok_or_else(ApiError::missing)?;
    if row.try_get::<_, bool>(3)? {
        tx.execute(
            "UPDATE keldryon.spectator_invites SET session_id=$3 WHERE match_id=$1 AND account_id=$2",
            &[&match_id,&actor,&session]).await?;
    }
    // Sparks revision 1 only. Future revisions need an explicit projection.
    Ok(json!({"state":row.try_get::<_,&str>(0)?,
              "version":row.try_get::<_,i32>(1)?,"remaining":row.try_get::<_,i32>(2)?}))
}

pub(super) async fn handle(
    tx: &Transaction<'_>,
    token: Option<&str>,
    op: &str,
    input: Value,
) -> ApiResult {
    let (actor, session) = auth::seat_identity(tx, token.unwrap_or_default()).await?;
    match op {
        "spectator.invite" | "spectator.revoke" => {
            grant(tx, actor, decode(input)?, op == "spectator.revoke").await
        }
        "spectator.get" => view(tx, actor, session, decode(input)?).await,
        _ => Err(ApiError::missing()),
    }
}
