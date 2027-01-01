//! Per-match ownership. Cluster assignments last through the worker heartbeat.
//! Every ready check and move also has an independent two-second write fence.
use super::{ApiError, ApiResult, game};
use serde_json::json;
use tokio_postgres::{Transaction, types::Type};

fn not_owner() -> ApiError {
    ApiError::new(409, "not_owner")
}

pub(super) async fn route(
    tx: &Transaction<'_>,
    actor: i64,
    match_id: i64,
    node: &str,
) -> ApiResult {
    let row = tx
        .query_opt(
            "WITH route AS (
                SELECT coalesce(l.epoch,0) AS epoch, l.owner,
                  CASE WHEN l.region IS NULL THEN l.expires_at
                       WHEN m.deadline > statement_timestamp() THEN n.expires_at END AS until_at
                FROM keldryon.matches m LEFT JOIN keldryon.match_leases l USING (match_id)
                LEFT JOIN keldryon.cluster_nodes n ON n.node=l.owner
                WHERE m.match_id = $1 AND ($2 IN (m.first_id, m.second_id)
                   OR EXISTS (SELECT FROM keldryon.team_seats WHERE match_id=$1 AND account_id=$2))
             )
             SELECT epoch, CASE WHEN until_at > statement_timestamp() THEN owner END,
                    CASE WHEN until_at > statement_timestamp()
                         THEN (extract(epoch FROM until_at) * 1000)::bigint END
             FROM route",
            &[&match_id, &actor],
        )
        .await?
        .ok_or_else(ApiError::missing)?;
    Ok(json!({
        "node": node,
        "epoch": row.try_get::<_, i64>(0)?,
        "owner": row.try_get::<_, Option<&str>>(1)?,
        "expires_at": row.try_get::<_, Option<i64>>(2)?,
    }))
}

/// Called under the game transaction lock. A rejected action rolls back its claim.
pub(super) async fn acquire(
    tx: &Transaction<'_>,
    actor: i64,
    match_id: i64,
    node: &str,
) -> Result<i64, ApiError> {
    // Only an existing owner may continue draining or use its own last slot.
    // A match predating the registry enters it on the next successful claim.
    let row = tx
        .query_typed_opt(
            "WITH participant AS (
                 SELECT m.match_id, l.region, l.owner,
                   CASE WHEN l.region IS NULL THEN l.expires_at
                        ELSE n.expires_at END > statement_timestamp() AS held
                 FROM keldryon.matches m LEFT JOIN keldryon.match_leases l USING(match_id)
                 LEFT JOIN keldryon.cluster_nodes n ON n.node=l.owner
                 WHERE m.match_id = $1 AND ($2 IN (m.first_id, m.second_id)
                   OR EXISTS (SELECT FROM keldryon.team_seats WHERE match_id=$1 AND account_id=$2))
             ), claimed AS (
                 INSERT INTO keldryon.match_leases AS l (match_id, owner, epoch, expires_at, region)
                 SELECT p.match_id, $3, 1,
                        date_trunc('milliseconds', statement_timestamp()) + interval '2 seconds',
                        target.region
                 FROM participant p LEFT JOIN keldryon.cluster_capacity target ON target.node=$3
                 WHERE (p.held IS NOT TRUE OR p.owner=$3)
                   AND ((p.region IS NULL AND NOT EXISTS (SELECT FROM keldryon.cluster_nodes))
                    OR (target.alive AND (p.region IS NULL OR p.region=target.region)
                        AND ((p.owner=$3 AND p.region IS NOT NULL) OR target.free>0)))
                 ON CONFLICT (match_id) DO UPDATE SET
                     owner = excluded.owner, expires_at = excluded.expires_at, region=excluded.region,
                     epoch = CASE WHEN (SELECT held FROM participant) THEN l.epoch
                                  ELSE l.epoch + 1 END
                 RETURNING epoch
             )
             SELECT (SELECT epoch FROM claimed) FROM participant",
            &[(&match_id,Type::INT8), (&actor,Type::INT8), (&node,Type::TEXT)],
        )
        .await?
        .ok_or_else(ApiError::missing)?;
    row.try_get::<_, Option<i64>>(0)?.ok_or_else(not_owner)
}

/// Recheck after all writes, including any award. Registration, draining and
/// takeover cannot interleave with this check under the game lock.
pub(super) async fn verify(
    tx: &Transaction<'_>,
    match_id: i64,
    node: &str,
    epoch: i64,
) -> Result<(), ApiError> {
    tx.query_typed_opt(
        "SELECT 1 FROM keldryon.match_leases l
         WHERE match_id = $1 AND owner = $2 AND epoch = $3 AND expires_at > clock_timestamp()
           AND (region IS NULL OR EXISTS (
             SELECT FROM keldryon.cluster_nodes n WHERE n.node=l.owner AND n.expires_at>clock_timestamp()
           ))",
        &[(&match_id,Type::INT8), (&node,Type::TEXT), (&epoch,Type::INT8)],
    )
    .await?
    .ok_or_else(not_owner)?;
    Ok(())
}

pub(super) async fn release(tx: &Transaction<'_>, node: &str) -> Result<(), ApiError> {
    game::lock(tx).await?;
    tx.execute(
        "UPDATE keldryon.cluster_nodes SET expires_at=date_trunc('milliseconds', statement_timestamp())
         WHERE node=$1",
        &[&node],
    ).await?;
    tx.execute(
        "UPDATE keldryon.match_leases SET owner = NULL, expires_at = NULL WHERE owner = $1",
        &[&node],
    )
    .await?;
    Ok(())
}
