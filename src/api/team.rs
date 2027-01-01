//! A matched party is only the source of its roster. Each accepted game
//! advances its own pinned board, independently of subsequent party changes.
use super::{ApiError, ApiResult, cluster, decode, economy, game, lease, party};
use crate::rules::{self, Fault, Seat};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_postgres::Transaction;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Join {
    party_id: i64,
    revision: i64,
    region: String,
    latency_ms: Option<i32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Cancel {
    queue_id: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Get {
    match_id: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ready {
    match_id: i64,
    accept: bool,
    region: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Move {
    match_id: i64,
    version: i32,
    command: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct History {
    #[serde(default = "history_limit")]
    limit: i64,
    #[serde(default = "first_page")]
    before: i64,
}

fn history_limit() -> i64 {
    20
}
fn first_page() -> i64 {
    9_007_199_254_740_991
}

fn fault(error: Fault) -> ApiError {
    match error {
        Fault::Rejected => ApiError::conflict(),
        Fault::Unavailable => ApiError::unavailable(),
    }
}

pub(super) async fn check_versions(tx: &Transaction<'_>) -> Result<(), ApiError> {
    let (key, revision) = rules::current();
    let size = rules::team_size() as i32;
    tx.query_opt(
        "SELECT 1 WHERE NOT EXISTS (
            SELECT FROM keldryon.team_games t JOIN keldryon.matches USING(match_id)
            WHERE deadline>statement_timestamp() AND (t.ruleset,t.revision,t.team_size)<>($1,$2,$3)
            UNION ALL SELECT FROM keldryon.team_queue
            WHERE deadline>statement_timestamp() AND (ruleset,rule_revision,team_size)<>($1,$2,$3)
        )",
        &[&key, &revision, &size],
    )
    .await?
    .ok_or_else(ApiError::unavailable)?;
    Ok(())
}

// Callers hold the party lock. Losing a confirmation invalidates the entire
// ticket or pending check, even if the departing player was the last to accept.
pub(super) async fn withdraw(tx: &Transaction<'_>, party_id: i64) -> Result<(), ApiError> {
    game::lock(tx).await?;
    tx.execute(
        "DELETE FROM keldryon.team_queue WHERE party_id=$1",
        &[&party_id],
    )
    .await?;
    tx.execute(
        "UPDATE keldryon.match_state SET declined=true,deadline=NULL
         WHERE state='ready' AND match_id IN
            (SELECT match_id FROM keldryon.team_seats WHERE party_id=$1)",
        &[&party_id],
    )
    .await?;
    Ok(())
}

async fn current(tx: &Transaction<'_>, actor: i64) -> ApiResult {
    let row = tx
        .query_opt(
            "SELECT 'queued',queue_id,NULL::bigint,(extract(epoch FROM deadline)*1000)::bigint
         FROM keldryon.team_queue JOIN keldryon.party_members USING(party_id)
         WHERE account_id=$1 AND deadline>statement_timestamp()
         UNION ALL
         SELECT state,NULL,match_id,(extract(epoch FROM deadline)*1000)::bigint
         FROM keldryon.team_seats JOIN keldryon.match_state USING(match_id)
         WHERE account_id=$1 AND deadline>statement_timestamp()",
            &[&actor],
        )
        .await?;
    let Some(row) = row else {
        return Ok(json!({"state":"idle","queue_id":null,"match_id":null,"expires_at":null}));
    };
    Ok(
        json!({"state":row.try_get::<_,&str>(0)?,"queue_id":row.try_get::<_,Option<i64>>(1)?,
        "match_id":row.try_get::<_,Option<i64>>(2)?,"expires_at":row.try_get::<_,i64>(3)?}),
    )
}

async fn members(
    tx: &Transaction<'_>,
    party: i64,
    revision: i64,
) -> Result<Option<Vec<i64>>, ApiError> {
    let rows = tx
        .query(
            "SELECT m.account_id,m.confirmed,a.disabled FROM keldryon.party_members m
         JOIN keldryon.parties p ON m.party_id=p.id
         JOIN keldryon.accounts a ON m.account_id=a.id
         WHERE p.id=$1 AND p.revision=$2 ORDER BY m.seat FOR KEY SHARE OF a",
            &[&party, &revision],
        )
        .await?;
    if rows.len() != rules::team_size() {
        return Ok(None);
    }
    let mut accounts = Vec::with_capacity(rows.len());
    for row in rows {
        if !row.try_get::<_, bool>(1)? || row.try_get::<_, bool>(2)? {
            return Ok(None);
        }
        accounts.push(row.try_get(0)?);
    }
    Ok(Some(accounts))
}

// Rechecking a measured ticket never extends its lifetime or changes its place.
// Sum points on the server. Equal team sizes let us compare means exactly.
async fn ticket(tx: &Transaction<'_>, join: &Join, players: &[i64]) -> Result<i64, ApiError> {
    let (key, pin) = rules::current();
    let size = rules::team_size() as i32;
    tx.execute(
        "DELETE FROM keldryon.team_queue WHERE deadline<=statement_timestamp()",
        &[],
    )
    .await?;
    // Plain FIFO retains its duplicate-join conflict. NULL never equals NULL.
    if let Some(row) = tx
        .query_opt(
            "SELECT queue_id FROM keldryon.team_queue WHERE party_id=$1 AND revision=$2
            AND region=$3 AND ruleset=$4 AND rule_revision=$5 AND team_size=$6 AND latency_ms=$7",
            &[
                &join.party_id,
                &join.revision,
                &join.region,
                &key,
                &pin,
                &size,
                &join.latency_ms,
            ],
        )
        .await?
    {
        return Ok(row.try_get(0)?);
    }
    game::check_free(tx, players).await?;
    tx.query_opt(
        "SELECT 1 WHERE NOT EXISTS (SELECT FROM keldryon.cluster_nodes)
         OR EXISTS (SELECT FROM keldryon.cluster_nodes
            WHERE region=$1 AND expires_at>statement_timestamp() AND drain_until IS NULL)",
        &[&join.region],
    )
    .await?
    .ok_or_else(|| ApiError::new(503, "region_unavailable"))?;
    let row = tx.query_one(
        "INSERT INTO keldryon.team_queue
            (party_id,revision,region,ruleset,rule_revision,team_size,latency_ms,points)
         VALUES ($1,$2,$3,$4,$5,$6,$7,
             CASE WHEN $7::integer IS NOT NULL THEN
                (SELECT coalesce(sum(points),0) FROM keldryon.wallet_ledger WHERE account_id=ANY($8))
             END)
         RETURNING queue_id",
        &[&join.party_id,&join.revision,&join.region,&key,&pin,&size,&join.latency_ms,&players],
    ).await?;
    Ok(row.try_get(0)?)
}

async fn join(tx: &Transaction<'_>, actor: i64, join: Join, node: &str) -> ApiResult {
    game::check_id(join.party_id)?;
    game::check_id(join.revision)?;
    if !cluster::valid_region(&join.region)
        || join.latency_ms.is_some_and(|ms| !(1..=150).contains(&ms))
    {
        return Err(ApiError::bad());
    }
    party::lock(tx).await?;
    game::lock(tx).await?;
    tx.query_opt(
        "SELECT 1 FROM keldryon.parties WHERE id=$1 AND leader_id=$2",
        &[&join.party_id, &actor],
    )
    .await?
    .ok_or_else(ApiError::forbidden)?;
    let own = members(tx, join.party_id, join.revision)
        .await?
        .ok_or_else(ApiError::conflict)?;
    let mine = ticket(tx, &join, &own).await?;
    while let Some(row) = tx
        .query_opt(
            "SELECT q.queue_id,q.party_id,q.revision
         FROM keldryon.team_queue q JOIN keldryon.team_queue me
           USING(region,ruleset,rule_revision,team_size)
         WHERE me.queue_id=$1 AND q.queue_id<>$1
           AND least(q.deadline,me.deadline)>statement_timestamp()
           AND ((q.latency_ms IS NULL AND me.latency_ms IS NULL)
             OR (abs(q.latency_ms-me.latency_ms)<=50
               AND abs(q.points-me.points)<=team_size * least(10,2+2*floor(
                 extract(epoch FROM statement_timestamp()-least(q.queued_at,me.queued_at))/30))))
         ORDER BY q.queue_id LIMIT 1",
            &[&mine],
        )
        .await?
    {
        let theirs: i64 = row.try_get(0)?;
        let other: i64 = row.try_get(1)?;
        let Some(opponents) = members(tx, other, row.try_get(2)?).await? else {
            // A stale party cannot strand later eligible teams in the region.
            tx.execute(
                "DELETE FROM keldryon.team_queue WHERE queue_id=$1",
                &[&theirs],
            )
            .await?;
            continue;
        };
        // The shorter remaining lifetime bounds both tickets. The admission
        // statement checks it after all account waits, together with capacity.
        let expires_first: i64 = tx
            .query_one(
                "SELECT queue_id FROM keldryon.team_queue WHERE queue_id IN ($1,$2)
             ORDER BY deadline,queue_id LIMIT 1",
                &[&mine, &theirs],
            )
            .await?
            .try_get(0)?;
        let (first, second, a, b) = if mine < theirs {
            (&own, &opponents, join.party_id, other)
        } else {
            (&opponents, &own, other, join.party_id)
        };
        let created = game::create(
            tx,
            first[0],
            second[0],
            60,
            game::Source::Team(expires_first),
            Some(&join.region),
            node,
        )
        .await?;
        let Some(id) = created else {
            tx.execute(
                "DELETE FROM keldryon.team_queue WHERE queue_id=$1",
                &[&expires_first],
            )
            .await?;
            if expires_first == mine {
                return current(tx, actor).await;
            }
            continue;
        };
        tx.execute(
            "INSERT INTO keldryon.team_games(match_id,ruleset,revision,team_size,region,measured)
             SELECT $1,ruleset,rule_revision,team_size,region,latency_ms IS NOT NULL
             FROM keldryon.team_queue WHERE queue_id=$2",
            &[&id, &mine],
        )
        .await?;
        let size = rules::team_size() as i32;
        let seats: Vec<_> = first.iter().chain(second).copied().collect();
        tx.execute(
            "INSERT INTO keldryon.team_seats(match_id,party_id,seat,team,account_id)
             SELECT $1,CASE WHEN pos<=$2::integer THEN $3::bigint ELSE $4::bigint END,
                    pos-1,CASE WHEN pos<=$2 THEN 1 ELSE 2 END,account_id
             FROM unnest($5::bigint[]) WITH ORDINALITY AS roster(account_id,pos)",
            &[&id, &size, &a, &b, &seats],
        )
        .await?;
        tx.execute(
            "DELETE FROM keldryon.team_queue WHERE queue_id IN ($1,$2)",
            &[&mine, &theirs],
        )
        .await?;
        return current(tx, actor).await;
    }
    // A full queue can still accept a party that immediately pairs.
    tx.query_opt(
        "SELECT 1 WHERE (SELECT count(*) FROM keldryon.team_queue)<=512",
        &[],
    )
    .await?
    .ok_or_else(|| ApiError::new(429, "queue_full"))?;
    current(tx, actor).await
}

async fn snapshot(tx: &Transaction<'_>, actor: i64, id: i64) -> ApiResult {
    let row = tx
        .query_opt(
            "SELECT json_build_object('match_id',match_id,'state',state,'ruleset',ruleset,'region',region,
            'revision',revision,'board',board,'version',t.version,'winner_team',winner_team,
            'expires_at',(extract(epoch FROM deadline)*1000)::bigint,
            'seats',(SELECT json_agg(json_build_object('account_id',account_id,'team',team,
                'ready',ready) ORDER BY seat) FROM keldryon.team_seats WHERE match_id=$1))
         FROM keldryon.team_games t JOIN keldryon.match_state USING(match_id)
         WHERE match_id=$1 AND EXISTS (
            SELECT FROM keldryon.team_seats WHERE match_id=$1 AND account_id=$2)",
            &[&id, &actor],
        )
        .await?
        .ok_or_else(ApiError::missing)?;
    Ok(row.try_get(0)?)
}

async fn history(
    tx: &Transaction<'_>,
    actor: i64,
    History { before, limit }: History,
) -> ApiResult {
    game::check_id(before)?;
    if !(1..=100).contains(&limit) {
        return Err(ApiError::bad());
    }
    let rows = tx
        .query(
            "SELECT json_build_object('match_id',match_id,'ruleset',ruleset,'revision',revision,
            'team',team,'winner_team',winner_team,'won',won)
         FROM keldryon.team_seats JOIN keldryon.team_games USING(match_id)
         WHERE account_id=$1 AND match_id<$2 AND won IS NOT NULL ORDER BY match_id DESC LIMIT $3",
            &[&actor, &before, &limit],
        )
        .await?;
    let items = rows
        .into_iter()
        .map(|r| r.try_get::<_, Value>(0))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(json!({"items":items}))
}

enum Action {
    Ready(bool, Option<String>),
    Play(i32, Value),
}

async fn apply(tx: &Transaction<'_>, actor: i64, id: i64, action: Action, node: &str) -> ApiResult {
    game::check_id(id)?;
    game::lock(tx).await?;
    let epoch = lease::acquire(tx, actor, id, node).await?;
    let row = tx
        .query_opt(
            "SELECT t.ruleset,t.revision,t.version,t.board,m.state,t.team_size,t.region,t.measured
         FROM keldryon.team_games t JOIN keldryon.match_state m USING(match_id)
         WHERE match_id=$1 FOR UPDATE",
            &[&id],
        )
        .await?
        .ok_or_else(ApiError::missing)?;
    let state: &str = row.try_get("state")?;
    let key: &str = row.try_get("ruleset")?;
    let revision: i32 = row.try_get("revision")?;
    if row.try_get::<_, i32>("team_size")? != rules::team_size() as i32
        || (key, revision) != rules::current()
    {
        return Err(ApiError::unavailable());
    }
    let rows = tx
        .query(
            "SELECT account_id,team,ready FROM keldryon.team_seats WHERE match_id=$1 ORDER BY seat",
            &[&id],
        )
        .await?;
    let mut all_ready = true;
    let mut roster = Vec::with_capacity(rows.len());
    for r in rows {
        let account_id = r.try_get(0)?;
        all_ready &= account_id == actor || r.try_get::<_, bool>(2)?;
        roster.push(Seat {
            account_id,
            team: r.try_get(1)?,
        });
    }
    match action {
        Action::Ready(accept, region) if state == "ready" => {
            if accept && row.try_get::<_, bool>("measured")? && region.is_none() {
                return Err(ApiError::bad());
            }
            if let Some(region) = region
                && region != row.try_get::<_, &str>("region")?
            {
                return Err(ApiError::conflict());
            }
            tx.query_opt(
                "UPDATE keldryon.team_seats SET ready=$3 WHERE match_id=$1 AND account_id=$2
                RETURNING seat",
                &[&id, &actor, &accept],
            )
            .await?
            .ok_or_else(ApiError::missing)?;
            if accept && all_ready {
                let initial = rules::start(key, revision, &roster).await.map_err(fault)?;
                tx.execute(
                    "UPDATE keldryon.team_games SET board=$2 WHERE match_id=$1",
                    &[&id, &initial],
                )
                .await?;
            }
            tx.query_opt(
                "UPDATE keldryon.match_state SET first_ready=$3,second_ready=$3,declined=NOT $2,
                 deadline=CASE WHEN NOT $2 THEN NULL
                    WHEN $3 THEN date_trunc('milliseconds',statement_timestamp())+interval '60 seconds'
                    ELSE deadline END WHERE match_id=$1 AND state='ready' RETURNING match_id",
                &[&id,&accept,&(accept&&all_ready)],
            ).await?.ok_or_else(ApiError::conflict)?;
        }
        Action::Play(version, command)
            if state == "playing" && row.try_get::<_, i32>("version")? == version =>
        {
            let result = rules::step(
                key,
                revision,
                &roster,
                actor,
                row.try_get("board")?,
                command,
            )
            .await
            .map_err(fault)?;
            let winner = result.winner;
            // Handler time counts against the old deadline. The matching row
            // stores a representative of the winning side for shared counters.
            tx.query_opt(
                "UPDATE keldryon.match_state SET
                 deadline=CASE WHEN $2::integer IS NULL THEN
                   date_trunc('milliseconds',statement_timestamp())+interval '60 seconds' END,
                 winner_id=CASE $2 WHEN 1 THEN first_id WHEN 2 THEN second_id END,
                 remaining=CASE WHEN $2 IS NULL THEN remaining ELSE 0 END
                 WHERE match_id=$1 AND state='playing' RETURNING match_id",
                &[&id, &winner],
            )
            .await?
            .ok_or_else(ApiError::conflict)?;
            tx.query_opt(
                "UPDATE keldryon.team_games SET board=$3,version=version+1,winner_team=$4
                 WHERE match_id=$1 AND version=$2 AND winner_team IS NULL RETURNING match_id",
                &[&id, &version, &result.state, &winner],
            )
            .await?
            .ok_or_else(ApiError::conflict)?;
            if let Some(team) = winner {
                let count = tx
                    .execute(
                        "UPDATE keldryon.team_seats SET won=(team=$2)
                    WHERE match_id=$1 AND won IS NULL",
                        &[&id, &team],
                    )
                    .await?;
                if count != roster.len() as u64 {
                    return Err(ApiError::unavailable());
                }
                for seat in roster.iter().filter(|s| s.team == team) {
                    economy::award(tx, seat.account_id, id).await?;
                }
            }
        }
        _ => return Err(ApiError::conflict()),
    }
    let reply = snapshot(tx, actor, id).await?;
    lease::verify(tx, id, node, epoch).await?;
    Ok(reply)
}

pub(super) async fn handle(
    tx: &Transaction<'_>,
    actor: i64,
    op: &str,
    input: Value,
    node: &str,
) -> ApiResult {
    match op {
        "team.join" => {
            if input.get("latency_ms").is_some_and(Value::is_null) {
                return Err(ApiError::bad());
            }
            join(tx, actor, decode(input)?, node).await
        }
        "team.current" => {
            decode::<Empty>(input)?;
            current(tx, actor).await
        }
        "team.cancel" => {
            let Cancel { queue_id } = decode(input)?;
            game::check_id(queue_id)?;
            party::lock(tx).await?;
            game::lock(tx).await?;
            let removed=tx.execute(
                "DELETE FROM keldryon.team_queue WHERE queue_id=$1 AND deadline>statement_timestamp()
                 AND party_id=(SELECT party_id FROM keldryon.party_members WHERE account_id=$2)",
                &[&queue_id,&actor],
            ).await?;
            Ok(json!({"cancelled":removed==1}))
        }
        "team.get" => {
            let Get { match_id } = decode(input)?;
            game::check_id(match_id)?;
            snapshot(tx, actor, match_id).await
        }
        "team.ready" => {
            if input.get("region").is_some_and(Value::is_null) {
                return Err(ApiError::bad());
            }
            let Ready {
                match_id,
                accept,
                region,
            } = decode(input)?;
            if region.as_deref().is_some_and(|r| !cluster::valid_region(r)) {
                return Err(ApiError::bad());
            }
            apply(tx, actor, match_id, Action::Ready(accept, region), node).await
        }
        "team.move" => {
            let Move {
                match_id,
                version,
                command,
            } = decode(input)?;
            if version < 0 {
                return Err(ApiError::bad());
            }
            apply(tx, actor, match_id, Action::Play(version, command), node).await
        }
        "team.history" => history(tx, actor, decode(input)?).await,
        _ => Err(ApiError::missing()),
    }
}
