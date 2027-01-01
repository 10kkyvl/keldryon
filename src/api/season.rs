//! UTC calendar months. First read after the boundary freezes every rank.
use super::{ApiError, ApiResult, decode, game};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_postgres::Transaction;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    #[serde(default = "current")]
    month: String,
    #[serde(default)]
    after: i64,
    #[serde(default = "default_limit")]
    limit: i64,
}

fn current() -> String {
    "current".into()
}

fn default_limit() -> i64 {
    20
}

pub(super) async fn handle(tx: &Transaction<'_>, op: &str, input: Value) -> ApiResult {
    if op != "season.top" {
        return Err(ApiError::missing());
    }
    let Page {
        month,
        after,
        limit,
    } = decode(input)?;
    if !(0..=9_007_199_254_740_991).contains(&after) || !(1..=100).contains(&limit) {
        return Err(ApiError::bad());
    }
    if month != "current" {
        let (year, part) = month.split_once('-').ok_or_else(ApiError::bad)?;
        if year.len() != 4
            || part.len() != 2
            || !part.bytes().all(|c| c.is_ascii_digit())
            || !matches!(year.parse::<u16>(), Ok(1000..=9999))
            || !matches!(part.parse::<u8>(), Ok(1..=12))
        {
            return Err(ApiError::bad());
        }
    }
    // Take a fresh timestamp *after* an in-flight win has committed or rolled back.
    game::lock(tx).await?;
    let row = tx.query_opt(
        "WITH today AS (SELECT date_trunc('month', statement_timestamp() AT TIME ZONE 'UTC') AS utc),
         request AS (SELECT utc, coalesce((nullif($1::text,'current')||'-01')::date,utc) AS start FROM today)
         SELECT to_char(start,'YYYY-MM-DD'), to_char(start+interval '1 month','YYYY-MM-DD'),
                start < utc OR EXISTS(SELECT FROM keldryon.closed_seasons WHERE month=start)
         FROM request WHERE start <= utc", &[&month]).await?.ok_or_else(ApiError::bad)?;
    let start: &str = row.try_get(0)?;
    let end: &str = row.try_get(1)?;
    let closed: bool = row.try_get(2)?;
    if closed && tx.execute(
        "INSERT INTO keldryon.closed_seasons VALUES ($1::text::date) ON CONFLICT DO NOTHING",
        &[&start]).await? == 1 {
        tx.execute(
            "INSERT INTO keldryon.season_results
             SELECT $1::text::date, rank, account_id, score FROM keldryon.season_board($1::text::date)",
            &[&start],
        ).await?;
    }
    let query = if closed {
        "SELECT rank,account_id,score FROM keldryon.season_results
         WHERE month=$1::text::date AND rank>$2 ORDER BY rank LIMIT $3"
    } else {
        "SELECT rank,account_id,score FROM keldryon.season_board($1::text::date)
         WHERE rank>$2 ORDER BY rank LIMIT $3"
    };
    let mut items = Vec::new();
    for r in tx.query(query, &[&start, &after, &limit]).await? {
        items.push(
            json!({"rank":r.try_get::<_,i64>(0)?, "account_id":r.try_get::<_,i64>(1)?,
                          "score":r.try_get::<_,i64>(2)?}),
        );
    }
    Ok(
        json!({"starts_at":format!("{start}T00:00:00Z"),"ends_at":format!("{end}T00:00:00Z"),
              "closed":closed, "items":items}),
    )
}
