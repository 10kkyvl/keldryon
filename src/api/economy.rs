use super::{ApiError, ApiResult, decode};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_postgres::Transaction;

const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct History {
    #[serde(default = "default_limit")]
    limit: i64,
    #[serde(default = "first_page")]
    before: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Top {
    #[serde(default = "default_limit")]
    limit: i64,
}

fn default_limit() -> i64 {
    20
}

fn first_page() -> i64 {
    MAX_SAFE_INTEGER
}

fn checked_limit(limit: i64) -> Result<i64, ApiError> {
    if (1..=100).contains(&limit) {
        Ok(limit)
    } else {
        Err(ApiError::bad())
    }
}

/// Commit the reward together with the authoritative match outcome.
pub(super) async fn award(
    tx: &Transaction<'_>,
    winner: i64,
    match_id: i64,
) -> Result<(), ApiError> {
    let row = tx
        .query_one("SELECT keldryon.award_match($1, $2)", &[&winner, &match_id])
        .await?;
    if row.try_get::<_, bool>(0)? {
        tx.execute(
            "INSERT INTO keldryon.item_grants(account_id,achievement,match_id,item,quantity)
             VALUES ($1,'first_win',$2,'victory_pin',1)
             ON CONFLICT (account_id,achievement) DO NOTHING",
            &[&winner, &match_id],
        )
        .await?;
        Ok(())
    } else {
        Err(ApiError::conflict())
    }
}

pub(super) async fn handle(tx: &Transaction<'_>, actor: i64, op: &str, input: Value) -> ApiResult {
    match op {
        "inventory.catalog" | "inventory.list" | "inventory.history" => {
            decode::<Empty>(input)?;
            let (key, query) = match op {
                "inventory.catalog" => ("items",
                    "SELECT json_build_object('item',item,'title',title) FROM keldryon.catalog ORDER BY item"),
                "inventory.list" => ("items",
                    "SELECT json_build_object('item',item,'quantity',sum(quantity))
                     FROM keldryon.item_grants WHERE account_id=$1 GROUP BY item ORDER BY item"),
                _ => ("grants",
                    "SELECT json_build_object('item',item,'quantity',quantity,'achievement',achievement,
                       'match_id',match_id,'granted_at',floor(extract(epoch FROM granted_at))::bigint)
                     FROM keldryon.item_grants WHERE account_id=$1 ORDER BY granted_at DESC,match_id DESC"),
            };
            let rows = if op == "inventory.catalog" {
                tx.query(query, &[]).await?
            } else {
                tx.query(query, &[&actor]).await?
            };
            let items = rows
                .into_iter()
                .map(|r| r.try_get::<_, Value>(0))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(json!({(key):items}))
        }
        "wallet.get" => {
            decode::<Empty>(input)?;
            let row = tx
                .query_one(
                    "SELECT coalesce(sum(coins), 0) FROM keldryon.wallet_ledger
                     WHERE account_id = $1",
                    &[&actor],
                )
                .await?;
            Ok(json!({"coins": row.try_get::<_, i64>(0)?}))
        }
        "wallet.history" => {
            let History { limit, before } = decode(input)?;
            let limit = checked_limit(limit)?;
            if !(1..=MAX_SAFE_INTEGER).contains(&before) {
                return Err(ApiError::bad());
            }
            let rows = tx
                .query(
                    r#"SELECT id, match_id, coins, points,
                              to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS.US"Z"')
                       FROM keldryon.wallet_ledger
                       WHERE account_id = $1 AND id < $2
                       ORDER BY id DESC LIMIT $3"#,
                    &[&actor, &before, &limit],
                )
                .await?;
            let mut items = Vec::with_capacity(rows.len());
            for row in rows {
                items.push(json!({
                    "id": row.try_get::<_, i64>(0)?,
                    "match_id": row.try_get::<_, i64>(1)?,
                    "coins": row.try_get::<_, i32>(2)?,
                    "points": row.try_get::<_, i32>(3)?,
                    "created_at": row.try_get::<_, String>(4)?
                }));
            }
            Ok(json!({"items": items}))
        }
        "leaderboard.top" => {
            let Top { limit } = decode(input)?;
            let limit = checked_limit(limit)?;
            let rows = tx
                .query(
                    "SELECT rank, account_id, name, score FROM keldryon.leaderboard
                     ORDER BY rank LIMIT $1",
                    &[&limit],
                )
                .await?;
            let mut items = Vec::with_capacity(rows.len());
            for row in rows {
                items.push(json!({
                    "rank": row.try_get::<_, i64>(0)?,
                    "account_id": row.try_get::<_, i64>(1)?,
                    "name": row.try_get::<_, String>(2)?,
                    "score": row.try_get::<_, i64>(3)?
                }));
            }
            Ok(json!({"items": items}))
        }
        "leaderboard.me" => {
            decode::<Empty>(input)?;
            let row = tx
                .query_opt(
                    "SELECT rank, score FROM keldryon.leaderboard WHERE account_id = $1",
                    &[&actor],
                )
                .await?;
            match row {
                Some(row) => Ok(json!({
                    "rank": row.try_get::<_, i64>(0)?,
                    "score": row.try_get::<_, i64>(1)?
                })),
                None => Ok(json!({"rank": null, "score": 0})),
            }
        }
        _ => Err(ApiError::missing()),
    }
}
