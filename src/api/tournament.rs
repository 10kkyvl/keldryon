//! A local knockout bracket. Every played slot is an ordinary budgeted Sparks match.
use super::{ApiError, ApiResult, cluster, decode, game};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_postgres::Transaction;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    region: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Key {
    tournament_id: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pair {
    tournament_id: i64,
    slot: i32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ResultKey {
    tournament_id: i64,
    slot: i32,
    match_id: i64,
}

async fn create(tx: &Transaction<'_>, actor: i64, Create { region }: Create) -> ApiResult {
    if !cluster::valid_region(&region) {
        return Err(ApiError::bad());
    }
    let id: i64 = tx
        .query_opt(
            "INSERT INTO keldryon.tournaments AS t(owner_id, region) VALUES ($1,$2)
         ON CONFLICT(owner_id) WHERE NOT started DO UPDATE SET region=t.region
         WHERE t.region=excluded.region RETURNING tournament_id",
            &[&actor, &region],
        )
        .await?
        .ok_or_else(ApiError::conflict)?
        .try_get(0)?;
    join(tx, actor, id).await
}

async fn join(tx: &Transaction<'_>, actor: i64, id: i64) -> ApiResult {
    game::check_id(id)?;
    let row = tx
        .query_opt(
            "SELECT started, EXISTS (SELECT FROM keldryon.tournament_players
         WHERE tournament_id=$1 AND account_id=$2),
         (SELECT count(*) FROM keldryon.tournament_players WHERE tournament_id=$1)
         FROM keldryon.tournaments WHERE tournament_id=$1",
            &[&id, &actor],
        )
        .await?
        .ok_or_else(ApiError::missing)?;
    if !row.try_get::<_, bool>(1)? {
        if row.try_get::<_, bool>(0)? || row.try_get::<_, i64>(2)? >= 8 {
            return Err(ApiError::conflict());
        }
        tx.execute(
            "INSERT INTO keldryon.tournament_players VALUES ($1,$2)",
            &[&id, &actor],
        )
        .await?;
    }
    Ok(json!({"tournament_id":id}))
}

async fn put_slot(
    tx: &Transaction<'_>,
    id: i64,
    slot: i32,
    first: Option<i64>,
    second: Option<i64>,
) -> Result<(), ApiError> {
    let (state, winner) = match (first, second) {
        (Some(_), Some(_)) => ("pending", None),
        (None, None) => ("absent", None),
        _ => ("bye", first.or(second)),
    };
    tx.execute(
        "INSERT INTO keldryon.tournament_slots(tournament_id,slot,first_id,second_id,state,winner_id,deadline)
         VALUES ($1,$2,$3,$4,$5,$6,CASE WHEN $5='pending'
         THEN date_trunc('milliseconds',statement_timestamp())+interval '5 minutes' END)",
         &[&id,&slot,&first,&second,&state,&winner]).await?;
    Ok(())
}

async fn start(tx: &Transaction<'_>, actor: i64, id: i64) -> ApiResult {
    game::check_id(id)?;
    let row = tx
        .query_opt(
            "SELECT owner_id,started FROM keldryon.tournaments WHERE tournament_id=$1",
            &[&id],
        )
        .await?
        .ok_or_else(ApiError::missing)?;
    if row.try_get::<_, i64>(0)? != actor {
        return Err(ApiError::forbidden());
    }
    if !row.try_get::<_, bool>(1)? {
        let players = tx.query(
            "SELECT account_id FROM keldryon.tournament_players WHERE tournament_id=$1 ORDER BY account_id",
            &[&id]).await?.iter().map(|r|r.try_get::<_,i64>(0)).collect::<Result<Vec<_>,_>>()?;
        let seeds: &[(usize, usize)] = match players.len() {
            4 => &[(1, 4), (2, 3)],
            5..=8 => &[(1, 8), (4, 5), (2, 7), (3, 6)],
            _ => return Err(ApiError::conflict()),
        };
        tx.execute(
            "UPDATE keldryon.tournaments SET started=true WHERE tournament_id=$1",
            &[&id],
        )
        .await?;
        for (index, &(left, right)) in seeds.iter().enumerate() {
            put_slot(
                tx,
                id,
                (seeds.len() + index) as i32,
                players.get(left - 1).copied(),
                players.get(right - 1).copied(),
            )
            .await?;
        }
        advance(tx, id).await?;
    }
    Ok(json!({"tournament_id":id}))
}

// Resolve deadlines on demand. A declined or expired ready check advances
// the sole player who accepted. During play, the player who ran out of time loses.
async fn advance(tx: &Transaction<'_>, id: i64) -> Result<(), ApiError> {
    tx.execute(
        "UPDATE keldryon.tournament_slots SET state='absent',deadline=NULL
         WHERE tournament_id=$1 AND state='pending' AND deadline<=statement_timestamp()",
        &[&id],
    )
    .await?;
    tx.execute(
        "WITH outcomes AS (
            SELECT match_id,state,CASE
              WHEN state='finished' THEN winner_id
              WHEN first_ready AND second_ready THEN CASE next_id WHEN first_id THEN second_id ELSE first_id END
              WHEN first_ready THEN first_id WHEN second_ready THEN second_id END AS winner
            FROM keldryon.match_state WHERE state IN ('expired','declined','finished')
         )
         UPDATE keldryon.tournament_slots s SET winner_id=m.winner, state=CASE
            WHEN m.state='finished' THEN 'won' WHEN m.winner IS NULL THEN 'absent' ELSE 'walkover' END
         FROM outcomes m WHERE s.tournament_id=$1 AND s.match_id=m.match_id AND s.state='paired'",
         &[&id]).await?;
    // At most two levels above the seeds. An empty subtree propagates a bye,
    // including an empty final when no entrant ever appeared.
    for slot in [3_i32, 2, 1] {
        if let Some(pair)=tx.query_opt(
            "SELECT a.winner_id,b.winner_id FROM keldryon.tournament_slots a
             JOIN keldryon.tournament_slots b USING(tournament_id)
             WHERE a.tournament_id=$1 AND a.slot=$2*2 AND b.slot=$2*2+1
               AND a.state NOT IN ('paired','pending') AND b.state NOT IN ('paired','pending')
               AND NOT EXISTS (SELECT FROM keldryon.tournament_slots WHERE tournament_id=$1 AND slot=$2)",
            &[&id,&slot]).await?{
            put_slot(tx,id,slot,pair.try_get(0)?,pair.try_get(1)?).await?;
        }
    }
    Ok(())
}

async fn get(tx: &Transaction<'_>, actor: i64, id: i64) -> ApiResult {
    game::check_id(id)?;
    tx.query_opt(
        "SELECT 1 FROM keldryon.tournament_players WHERE tournament_id=$1 AND account_id=$2",
        &[&id, &actor],
    )
    .await?
    .ok_or_else(ApiError::missing)?;
    advance(tx, id).await?;
    let row = tx.query_one(
        "SELECT json_build_object(
           'tournament_id',t.tournament_id,'owner_id',t.owner_id,'region',t.region,
           'state',CASE WHEN NOT started THEN 'registration' WHEN f.winner_id IS NOT NULL THEN 'finished'
                        WHEN f.state='absent' THEN 'no_winner' ELSE 'running' END,
           'winner_id',f.winner_id,
           'players',(SELECT json_agg(account_id ORDER BY account_id) FROM keldryon.tournament_players
                      WHERE tournament_id=$1),
           'slots',coalesce((SELECT json_agg(json_build_object(
             'slot',s.slot,'first_id',s.first_id,'second_id',s.second_id,'winner_id',s.winner_id,
             'state',s.state,'match_id',s.match_id,
             'expires_at',(extract(epoch FROM coalesce(s.deadline,m.deadline))*1000)::bigint
           ) ORDER BY s.slot) FROM keldryon.tournament_slots s
             LEFT JOIN keldryon.matches m USING(match_id) WHERE tournament_id=$1),'[]'::json))
         FROM keldryon.tournaments t LEFT JOIN keldryon.tournament_slots f
           ON f.tournament_id=t.tournament_id AND f.slot=1 WHERE t.tournament_id=$1", &[&id]).await?;
    Ok(row.try_get(0)?)
}

async fn play(
    tx: &Transaction<'_>,
    actor: i64,
    Pair {
        tournament_id: id,
        slot,
    }: Pair,
    node: &str,
) -> ApiResult {
    check_pair(id, slot)?;
    let row = tx
        .query_opt(
            "SELECT first_id,second_id,match_id,region FROM keldryon.tournament_slots
         JOIN keldryon.tournaments USING(tournament_id)
         WHERE tournament_id=$1 AND slot=$2 AND $3 IN (first_id,second_id)
           AND (match_id IS NOT NULL OR deadline>statement_timestamp())",
            &[&id, &slot, &actor],
        )
        .await?
        .ok_or_else(ApiError::missing)?;
    if let Some(mid) = row.try_get::<_, Option<i64>>(2)? {
        return Ok(json!({"match_id":mid}));
    }
    let (first, second, region): (i64, i64, &str) =
        (row.try_get(0)?, row.try_get(1)?, row.try_get(3)?);
    let players = [first, second];
    game::check_free(tx, &players).await?;
    if tx
        .query(
            "SELECT id FROM keldryon.accounts WHERE id=ANY($1) AND NOT disabled FOR KEY SHARE",
            &[&&players[..]],
        )
        .await?
        .len()
        != 2
    {
        return Err(ApiError::conflict());
    }
    let mid = game::create(
        tx,
        first,
        second,
        60,
        game::Source::Tournament,
        Some(region),
        node,
    )
    .await?
    .ok_or_else(ApiError::conflict)?;
    if tx
        .execute(
            "UPDATE keldryon.tournament_slots SET match_id=$3,state='paired',deadline=NULL
         WHERE tournament_id=$1 AND slot=$2 AND state='pending' AND deadline>statement_timestamp()",
            &[&id, &slot, &mid],
        )
        .await?
        != 1
    {
        return Err(ApiError::conflict());
    }
    Ok(json!({"match_id":mid}))
}

fn check_pair(id: i64, slot: i32) -> Result<(), ApiError> {
    game::check_id(id)?;
    if !(1..=7).contains(&slot) {
        return Err(ApiError::bad());
    }
    Ok(())
}

async fn result(
    tx: &Transaction<'_>,
    actor: i64,
    ResultKey {
        tournament_id: id,
        slot,
        match_id,
    }: ResultKey,
) -> ApiResult {
    check_pair(id, slot)?;
    game::check_id(match_id)?;
    // Only the bound, server-settled result is admissible. No client score or winner.
    let row=tx.query_opt(
        "SELECT m.winner_id FROM keldryon.tournament_slots s JOIN keldryon.matches m USING(match_id)
         WHERE s.tournament_id=$1 AND s.slot=$2 AND s.match_id=$3 AND $4 IN (s.first_id,s.second_id)",
        &[&id,&slot,&match_id,&actor]).await?.ok_or_else(ApiError::missing)?;
    let winner = row
        .try_get::<_, Option<i64>>(0)?
        .ok_or_else(ApiError::conflict)?;
    advance(tx, id).await?;
    Ok(json!({"winner_id":winner}))
}

pub(super) async fn handle(
    tx: &Transaction<'_>,
    actor: i64,
    op: &str,
    input: Value,
    node: &str,
) -> ApiResult {
    game::lock(tx).await?;
    match op {
        "tournament.create" => create(tx, actor, decode(input)?).await,
        "tournament.join" => join(tx, actor, decode::<Key>(input)?.tournament_id).await,
        "tournament.start" => start(tx, actor, decode::<Key>(input)?.tournament_id).await,
        "tournament.get" => get(tx, actor, decode::<Key>(input)?.tournament_id).await,
        "tournament.play" => play(tx, actor, decode(input)?, node).await,
        "tournament.result" => result(tx, actor, decode(input)?).await,
        _ => Err(ApiError::missing()),
    }
}
