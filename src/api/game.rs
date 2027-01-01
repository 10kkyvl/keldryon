//! Persistent two-player matchmaking and the twelve-spark duel.
use super::rules::Ruleset;
use super::{ApiError, ApiResult, cluster, decode, lease, match_recovery};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_postgres::Transaction;

const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;

fn any_gap() -> i64 {
    MAX_SAFE_INTEGER
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Join {
    region: String,
    turn_seconds: i32,
    #[serde(default = "any_gap")]
    max_win_gap: i64,
    #[serde(default)]
    ruleset: Ruleset,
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
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Move {
    match_id: i64,
    version: i32,
    take: i32,
}

pub(super) fn check_id(id: i64) -> Result<(), ApiError> {
    if (1..=MAX_SAFE_INTEGER).contains(&id) {
        Ok(())
    } else {
        Err(ApiError::bad())
    }
}

// One transaction lock orders queue and match mutations, including lobby challenges.
// In particular, a join cannot race a turn which renews a nearly expired deadline.
pub(super) async fn lock(tx: &Transaction<'_>) -> Result<(), ApiError> {
    let _wait = crate::metrics::LOCK.start();
    tx.batch_execute("SELECT pg_advisory_xact_lock(384271, 5)")
        .await?;
    Ok(())
}

pub(super) async fn check_free(tx: &Transaction<'_>, players: &[i64]) -> Result<(), ApiError> {
    tx.execute(
        "DELETE FROM keldryon.game_queue q WHERE deadline <= statement_timestamp()
            OR EXISTS (SELECT FROM keldryon.accounts a WHERE a.id = q.account_id AND a.disabled)",
        &[],
    )
    .await?;
    let busy = tx
        .query_one(
            "SELECT EXISTS (SELECT FROM keldryon.game_queue WHERE account_id = ANY($1))
             OR EXISTS (SELECT FROM keldryon.team_queue q JOIN keldryon.party_members p USING(party_id)
                        WHERE p.account_id = ANY($1) AND q.deadline > statement_timestamp())
             OR EXISTS (SELECT FROM keldryon.team_seats s JOIN keldryon.matches m USING(match_id)
                        WHERE s.account_id = ANY($1) AND m.deadline > statement_timestamp())
             OR EXISTS (SELECT FROM keldryon.matches
                        WHERE (first_id = ANY($1) OR second_id = ANY($1))
                          AND deadline > statement_timestamp())",
            &[&players],
        )
        .await?;
    if busy.try_get::<_, bool>(0)? {
        return Err(ApiError::conflict());
    }
    Ok(())
}

pub(super) enum Source {
    Team(i64),
    Lobby(i64),
    Tournament,
    Ticket(i64, Ruleset),
}

// All paths hold the game lock and the participants' account locks. A wait
// can outlast presence or a ticket. Use one clock for eligibility, capacity
// (including the UTC period) and the new ready deadline.
pub(super) async fn create(
    tx: &Transaction<'_>,
    first: i64,
    second: i64,
    seconds: i32,
    source: Source,
    region: Option<&str>,
    node: &str,
) -> Result<Option<i64>, ApiError> {
    let (lobby, ticket, ruleset) = match source {
        Source::Lobby(id) => (Some(id), None, Some(Ruleset::Sparks.key())),
        Source::Team(id) => (None, Some(id), None),
        Source::Tournament => (None, None, Some(Ruleset::Sparks.key())),
        Source::Ticket(id, rules) => (None, Some(id), Some(rules.key())),
    };
    let row = tx
        .query_one(
            "WITH request AS (
            SELECT coalesce($7::text, (SELECT region FROM keldryon.cluster_nodes WHERE node=$8)) AS region,
                   EXISTS(SELECT FROM keldryon.cluster_nodes) AS clustered
        ), admission AS (
            SELECT CASE WHEN $4::bigint IS NOT NULL THEN
                (SELECT count(*) = 2 FROM keldryon.lobby_members
                 WHERE lobby_id = $4 AND account_id IN ($1, $2)
                   AND heartbeat_at > statement_timestamp() - interval '30 seconds')
            -- Tournament admission rechecks the slot deadline when linking
            -- the match, rolling back this entire transaction on expiry.
            WHEN $5::bigint IS NULL THEN true
            WHEN $6::text IS NULL THEN EXISTS (
                SELECT FROM keldryon.team_queue WHERE queue_id=$5 AND deadline>statement_timestamp()
            )
            ELSE EXISTS (
                SELECT FROM keldryon.game_queue
                WHERE queue_id = $5 AND account_id = $1 AND deadline > statement_timestamp()
            ) END AS eligible,
            enabled AND slots <= (SELECT count(*) FROM keldryon.matches
                                  WHERE deadline > statement_timestamp()) AS at_capacity,
            clustered, request.region, target.node, target.free, target.expires_at
            FROM keldryon.budget_current CROSS JOIN request
            LEFT JOIN LATERAL (
                SELECT node, free, expires_at FROM keldryon.cluster_capacity
                WHERE region=request.region AND alive AND drain_until IS NULL
                ORDER BY free DESC, name LIMIT 1
            ) target ON true
        ), created AS (
            INSERT INTO keldryon.matches(first_id, second_id, turn_seconds)
            SELECT $1, $2, $3 FROM admission
            WHERE eligible AND NOT at_capacity AND (NOT clustered OR free > 0) RETURNING match_id
        ), pinned AS (
            INSERT INTO keldryon.match_rules(match_id, ruleset) SELECT match_id, $6 FROM created WHERE $6 IS NOT NULL
        ), assigned AS (
            INSERT INTO keldryon.match_leases(match_id, owner, epoch, expires_at, region)
            SELECT match_id, node, 1, expires_at, region FROM created CROSS JOIN admission
            WHERE clustered
        )
        SELECT eligible, clustered AND node IS NULL, at_capacity OR coalesce(free=0,false),
               (SELECT match_id FROM created) FROM admission",
            &[&first, &second, &seconds, &lobby, &ticket, &ruleset, &region, &node],
        )
        .await?;
    if !row.try_get::<_, bool>(0)? {
        return Ok(None);
    }
    if row.try_get::<_, bool>(1)? {
        return Err(ApiError::new(503, "region_unavailable"));
    }
    if row.try_get::<_, bool>(2)? {
        return Err(ApiError::new(429, "capacity_full"));
    }
    Ok(Some(row.try_get(3)?))
}

pub(super) async fn challenge(
    tx: &Transaction<'_>,
    actor: i64,
    opponent: i64,
    lobby: i64,
    region: Option<&str>,
    node: &str,
) -> ApiResult {
    if actor == opponent || region.is_some_and(|r| !cluster::valid_region(r)) {
        return Err(ApiError::bad());
    }
    lock(tx).await?;
    check_free(tx, &[actor, opponent]).await?;
    tx.query_opt(
        "SELECT id FROM keldryon.accounts WHERE id = $1 AND NOT disabled FOR KEY SHARE",
        &[&opponent],
    )
    .await?
    .ok_or_else(ApiError::missing)?;
    let match_id = create(tx, actor, opponent, 60, Source::Lobby(lobby), region, node)
        .await?
        .ok_or_else(ApiError::conflict)?;
    Ok(json!({"match_id": match_id}))
}

async fn current(tx: &Transaction<'_>, actor: i64) -> ApiResult {
    let row = tx.query_opt(
        "SELECT 'queued' AS state, queue_id, NULL::bigint AS match_id, region, turn_seconds,
                (extract(epoch FROM deadline) * 1000)::bigint AS expires_at
         FROM keldryon.game_queue WHERE account_id = $1 AND deadline > statement_timestamp()
         UNION ALL
         SELECT state, NULL, match_id, NULL, turn_seconds,
                (extract(epoch FROM deadline) * 1000)::bigint
         FROM keldryon.match_state m WHERE $1 IN (first_id, second_id) AND deadline > statement_timestamp()
           AND NOT EXISTS (SELECT FROM keldryon.team_games t WHERE t.match_id=m.match_id)",
        &[&actor],
    ).await?;
    let Some(row) = row else {
        return Ok(json!({"state": "idle", "queue_id": null, "match_id": null,
                         "region": null, "turn_seconds": null, "expires_at": null}));
    };
    Ok(json!({
        "state": row.try_get::<_, &str>("state")?,
        "queue_id": row.try_get::<_, Option<i64>>("queue_id")?,
        "match_id": row.try_get::<_, Option<i64>>("match_id")?,
        "region": row.try_get::<_, Option<&str>>("region")?,
        "turn_seconds": row.try_get::<_, i32>("turn_seconds")?,
        "expires_at": row.try_get::<_, i64>("expires_at")?,
    }))
}

async fn join(
    tx: &Transaction<'_>,
    actor: i64,
    Join {
        region,
        turn_seconds,
        max_win_gap,
        ruleset,
    }: Join,
    node: &str,
) -> ApiResult {
    if !matches!(turn_seconds, 60 | 300)
        || !(0..=MAX_SAFE_INTEGER).contains(&max_win_gap)
        || !cluster::valid_region(&region)
    {
        return Err(ApiError::bad());
    }
    lock(tx).await?;
    check_free(tx, &[actor]).await?;
    // An account cannot play another game while queued, so this snapshot stays valid.
    let wins: i64 = tx
        .query_one(
            "SELECT count(*) FROM keldryon.wallet_ledger WHERE account_id = $1",
            &[&actor],
        )
        .await?
        .try_get(0)?;
    // Retry the next FIFO candidate if the first one expired while waiting.
    // No other join can add tickets under this lock.
    while let Some(row) = tx
        .query_opt(
            "SELECT q.queue_id, q.account_id FROM keldryon.game_queue q
             JOIN keldryon.accounts a ON a.id = q.account_id
             WHERE q.region = $1 AND q.turn_seconds = $2 AND NOT a.disabled AND q.ruleset = $5
               AND abs(q.wins - $3) <= least(q.max_win_gap, $4)
               AND q.deadline > statement_timestamp()
             ORDER BY q.queue_id LIMIT 1 FOR KEY SHARE OF a",
            &[&region, &turn_seconds, &wins, &max_win_gap, &ruleset.key()],
        )
        .await?
    {
        let id = row.try_get(0)?;
        let matched = create(
            tx,
            row.try_get(1)?,
            actor,
            turn_seconds,
            Source::Ticket(id, ruleset),
            Some(&region),
            node,
        )
        .await?;
        tx.execute(
            "DELETE FROM keldryon.game_queue WHERE queue_id = $1",
            &[&id],
        )
        .await?;
        if matched.is_some() {
            return current(tx, actor).await;
        }
    }
    // Waiting consumes no slot, but reject a region with no accepting node.
    tx.query_opt(
        "SELECT 1 WHERE NOT EXISTS (SELECT FROM keldryon.cluster_nodes)
          OR EXISTS (SELECT FROM keldryon.cluster_nodes
            WHERE region=$1 AND expires_at > statement_timestamp() AND drain_until IS NULL)",
        &[&region],
    )
    .await?
    .ok_or_else(|| ApiError::new(503, "region_unavailable"))?;
    if tx
        .execute(
            "INSERT INTO keldryon.game_queue(account_id, region, turn_seconds, wins, max_win_gap, ruleset)
             SELECT $1, $2, $3, $4, $5, $6 WHERE (SELECT count(*) FROM keldryon.game_queue) < 512",
            &[&actor, &region, &turn_seconds, &wins, &max_win_gap, &ruleset.key()],
        )
        .await?
        == 0
    {
        return Err(ApiError::new(429, "queue_full"));
    }
    current(tx, actor).await
}

async fn get(tx: &Transaction<'_>, actor: i64, match_id: i64) -> ApiResult {
    check_id(match_id)?;
    let (row, _) = match_recovery::load(tx, actor, match_id).await?;
    Ok(json!({
        "match_id": match_id,
        "state": row.try_get::<_, &str>("state")?,
        "first_id": row.try_get::<_, i64>("first_id")?,
        "second_id": row.try_get::<_, i64>("second_id")?,
        "first_ready": row.try_get::<_, bool>("first_ready")?,
        "second_ready": row.try_get::<_, bool>("second_ready")?,
        "turn_seconds": row.try_get::<_, i32>("turn_seconds")?,
        "expires_at": row.try_get::<_, Option<i64>>("expires_at")?,
        "turn_id": row.try_get::<_, Option<i64>>("turn_id")?,
        "version": row.try_get::<_, i32>("version")?,
        "remaining": row.try_get::<_, i32>("remaining")?,
        "last_take": row.try_get::<_, i32>("last_take")?,
        "winner_id": row.try_get::<_, Option<i64>>("winner_id")?,
    }))
}

async fn checked_snapshot(
    tx: &Transaction<'_>,
    actor: i64,
    match_id: i64,
    node: &str,
    epoch: i64,
) -> ApiResult {
    let snapshot = get(tx, actor, match_id).await?;
    lease::verify(tx, match_id, node, epoch).await?;
    Ok(snapshot)
}

async fn ready(
    tx: &Transaction<'_>,
    actor: i64,
    Ready { match_id, accept }: Ready,
    node: &str,
) -> ApiResult {
    check_id(match_id)?;
    lock(tx).await?;
    let epoch = lease::acquire(tx, actor, match_id, node).await?;
    let changed = tx.execute(
        "UPDATE keldryon.match_state SET
             first_ready = CASE WHEN first_id = $2 THEN $3 ELSE first_ready END,
             second_ready = CASE WHEN second_id = $2 THEN $3 ELSE second_ready END,
             declined = NOT $3,
             deadline = CASE WHEN NOT $3 THEN NULL
                             WHEN (first_ready OR first_id = $2) AND (second_ready OR second_id = $2)
                             THEN date_trunc('milliseconds', statement_timestamp())
                                  + turn_seconds * interval '1 second'
                             ELSE deadline END
         WHERE match_id = $1 AND $2 IN (first_id, second_id) AND state = 'ready'
           AND NOT EXISTS (SELECT FROM keldryon.team_games WHERE match_id=$1)",
        &[&match_id, &actor, &accept],
    ).await?;
    if changed == 0 {
        return Err(ApiError::conflict());
    }
    super::dispatch::prepare(tx, match_id).await?;
    match_recovery::start(tx, match_id).await?;
    checked_snapshot(tx, actor, match_id, node, epoch).await
}

async fn play(
    tx: &Transaction<'_>,
    actor: i64,
    Move {
        match_id,
        version,
        take,
    }: Move,
    node: &str,
) -> ApiResult {
    check_id(match_id)?;
    if !(0..=12).contains(&version) || !(1..=3).contains(&take) {
        return Err(ApiError::bad());
    }
    lock(tx).await?;
    let epoch = lease::acquire(tx, actor, match_id, node).await?;
    tx.query_opt(
        "SELECT 1 FROM keldryon.match_state
         WHERE match_id=$1 AND version=$2 AND state='playing'
           AND NOT EXISTS (SELECT FROM keldryon.team_games WHERE match_id=$1) FOR UPDATE",
        &[&match_id, &version],
    )
    .await?
    .ok_or_else(ApiError::conflict)?;
    let (row, counter) = match_recovery::load(tx, actor, match_id).await?;
    let counter = counter.ok_or_else(ApiError::conflict)?;
    let remaining = counter.play(&row, actor, take)?;
    // Recheck the clock at the write even if a rule handler was delayed.
    let row = tx
        .query_opt(
            "UPDATE keldryon.match_state SET
             version = version + 1, remaining = $5, last_take = $4,
             winner_id = CASE WHEN $5=0 THEN next_id END,
             deadline = CASE WHEN $5>0 THEN date_trunc('milliseconds', statement_timestamp())
                             + turn_seconds * interval '1 second' END
         WHERE match_id = $1 AND next_id = $2 AND version = $3 AND state = 'playing'
         RETURNING winner_id, floor(extract(epoch FROM statement_timestamp()) * 1000)::bigint",
            &[&match_id, &actor, &version, &take, &remaining],
        )
        .await?;
    let row = row.ok_or_else(ApiError::conflict)?;
    let winner = row.try_get::<_, Option<i64>>(0)?;
    counter.record(tx, actor, take, row.try_get(1)?).await?;
    if let Some(winner) = winner {
        super::economy::award(tx, winner, match_id).await?;
    }
    checked_snapshot(tx, actor, match_id, node, epoch).await
}

pub(super) async fn handle(
    tx: &Transaction<'_>,
    actor: i64,
    op: &str,
    input: Value,
    node: &str,
) -> ApiResult {
    match op {
        "queue.join" => join(tx, actor, decode(input)?, node).await,
        "queue.cancel" => {
            let Cancel { queue_id } = decode(input)?;
            check_id(queue_id)?;
            lock(tx).await?;
            let removed = tx
                .execute(
                    "DELETE FROM keldryon.game_queue WHERE account_id = $1 AND queue_id = $2
                   AND deadline > statement_timestamp()",
                    &[&actor, &queue_id],
                )
                .await?;
            Ok(json!({"cancelled": removed == 1}))
        }
        "match.current" => {
            decode::<Empty>(input)?;
            current(tx, actor).await
        }
        "match.rules" => {
            let Get { match_id } = decode(input)?;
            check_id(match_id)?;
            let row = tx
                .query_opt(
                    "SELECT r.ruleset FROM keldryon.matches m
                 JOIN keldryon.match_rules r USING(match_id)
                 WHERE match_id=$1 AND $2 IN (m.first_id,m.second_id)",
                    &[&match_id, &actor],
                )
                .await?
                .ok_or_else(ApiError::missing)?;
            Ok(json!({"ruleset":row.try_get::<_,&str>(0)?}))
        }
        "match.get" => {
            let Get { match_id } = decode(input)?;
            get(tx, actor, match_id).await
        }
        "match.route" => {
            let Get { match_id } = decode(input)?;
            check_id(match_id)?;
            lease::route(tx, actor, match_id, node).await
        }
        "match.ready" => ready(tx, actor, decode(input)?, node).await,
        "match.move" => play(tx, actor, decode(input)?, node).await,
        _ => Err(ApiError::missing()),
    }
}
