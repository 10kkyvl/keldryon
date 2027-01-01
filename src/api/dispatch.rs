//! Compiled rule revisions and a one-match handoff to a trusted studio worker.
use super::{ApiError, ApiResult, auth, cluster, decode, economy, game, lease, rules::Ruleset};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio_postgres::Transaction;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    ruleset: Ruleset,
    revision: i32,
    action: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Key {
    match_id: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Assignment {
    match_id: i64,
    server: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Launch {
    match_id: i64,
    server: String,
    server_token: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Control {
    match_id: i64,
    server: String,
    action: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Outcome {
    match_id: i64,
    winner_id: i64,
    ticks: i32,
    simulation_ns: i64,
}

fn check(id: i64) -> Result<(), ApiError> {
    (1..=9_007_199_254_740_991)
        .contains(&id)
        .then_some(())
        .ok_or_else(ApiError::bad)
}

// Historical rows remain readable even after a retired implementation is removed.
pub(super) async fn check_versions(tx: &Transaction<'_>) -> Result<(), ApiError> {
    let rows = tx
        .query(
            "SELECT ruleset, revision FROM keldryon.rule_defaults UNION
         SELECT r.ruleset,r.revision FROM keldryon.matches m
         LEFT JOIN keldryon.match_rules r USING(match_id) WHERE m.deadline > statement_timestamp()
           AND NOT EXISTS (SELECT FROM keldryon.team_games t WHERE t.match_id=m.match_id)",
            &[],
        )
        .await?;
    for row in rows {
        let rule = Ruleset::from_key(row.try_get(0)?).ok_or_else(ApiError::unavailable)?;
        if !rule.supports(row.try_get(1)?) {
            return Err(ApiError::unavailable());
        }
    }
    Ok(())
}

async fn policy(tx: &Transaction<'_>, rule: Rule) -> ApiResult {
    let name = rule.ruleset.key();
    if !rule.ruleset.supports(rule.revision) {
        return Err(ApiError::bad());
    }
    game::lock(tx).await?;
    let row = tx
        .query_one(
            "SELECT revision, EXISTS (SELECT FROM keldryon.match_rules r
         JOIN keldryon.matches m USING(match_id) WHERE r.ruleset=$1 AND r.revision=$2
         AND m.deadline>statement_timestamp()) FROM keldryon.rule_defaults WHERE ruleset=$1",
            &[&name, &rule.revision],
        )
        .await?;
    let mut active: i32 = row.try_get(0)?;
    let in_use: bool = row.try_get(1)?;
    match rule.action.as_str() {
        "activate" => {
            active = rule.revision;
            tx.execute(
                "UPDATE keldryon.rule_defaults SET revision=$2 WHERE ruleset=$1",
                &[&name, &active],
            )
            .await?;
        }
        "check_removal" if in_use || active == rule.revision => return Err(ApiError::conflict()),
        "check_removal" | "inspect" => {}
        _ => return Err(ApiError::bad()),
    }
    Ok(json!({"active":active, "in_use":in_use}))
}

// Silence before or after allocation releases the same deadline-based slot.
pub(super) async fn prepare(tx: &Transaction<'_>, id: i64) -> Result<(), ApiError> {
    tx.execute("UPDATE keldryon.matches m SET deadline=date_trunc('milliseconds', statement_timestamp())+interval '10 seconds'
        FROM keldryon.match_rules r WHERE m.match_id=$1 AND r.match_id=m.match_id
          AND r.ruleset='arena' AND m.first_ready AND m.second_ready", &[&id]).await?;
    Ok(())
}

fn ticket() -> Result<String, ApiError> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| ApiError::unavailable())?;
    Ok(format!("{:032x}", u128::from_be_bytes(bytes)))
}

// Inspecting an uncertain outcome never acquires another slot or discloses a ticket.
// The game lock also orders cancellation against the worker's startup acknowledgement.
async fn control(tx: &Transaction<'_>, input: Value, node: &str) -> ApiResult {
    let Control {
        match_id: id,
        server,
        action,
    } = decode(input)?;
    check(id)?;
    if !cluster::valid_region(&server) || !matches!(action.as_str(), "inspect" | "cancel") {
        return Err(ApiError::bad());
    }
    game::lock(tx).await?;
    let row = tx
        .query_opt(
            "SELECT first_id, winner_id, (extract(epoch FROM deadline)*1000)::bigint,
            d.server, CASE
                WHEN state='finished' THEN 'finished'
                WHEN d.cancelled_at IS NOT NULL THEN 'cancelled'
                WHEN state<>'playing' THEN state
                WHEN NOT dispatched THEN 'available'
                WHEN d.match_id IS NULL THEN 'unavailable'
                WHEN started_at IS NOT NULL THEN 'started'
                ELSE 'pending' END
         FROM keldryon.match_state JOIN keldryon.match_rules USING(match_id)
         LEFT JOIN keldryon.arena_dispatch d USING(match_id)
         WHERE match_id=$1 AND ruleset='arena'",
            &[&id],
        )
        .await?
        .ok_or_else(ApiError::missing)?;
    if row
        .try_get::<_, Option<&str>>(3)?
        .is_some_and(|s| s != server)
    {
        return Err(ApiError::conflict());
    }
    let mut state: &str = row.try_get(4)?;
    if action == "cancel" && state != "cancelled" {
        if state != "pending" {
            return Err(ApiError::conflict());
        }
        let epoch = lease::acquire(tx, row.try_get(0)?, id, node).await?;
        tx.query_opt(
            "UPDATE keldryon.arena_dispatch SET first_ticket=NULL,second_ticket=NULL,
            cancelled_at=statement_timestamp() WHERE match_id=$1 AND started_at IS NULL
            AND cancelled_at IS NULL RETURNING match_id",
            &[&id],
        )
        .await?
        .ok_or_else(ApiError::conflict)?;
        tx.query_opt(
            "UPDATE keldryon.matches SET deadline=date_trunc('milliseconds',statement_timestamp())
            WHERE match_id=$1 AND deadline>statement_timestamp() RETURNING match_id",
            &[&id],
        )
        .await?
        .ok_or_else(ApiError::conflict)?;
        lease::verify(tx, id, node, epoch).await?;
        state = "cancelled";
    }
    let expires = if state == "cancelled" {
        None
    } else {
        row.try_get::<_, Option<i64>>(2)?
    };
    Ok(json!({"state":state, "expires_at":expires,"winner_id":row.try_get::<_,Option<i64>>(1)?}))
}

pub(super) async fn manage(tx: &Transaction<'_>, op: &str, input: Value, node: &str) -> ApiResult {
    if op == "admin.rule" {
        return policy(tx, decode(input)?).await;
    }
    if op == "admin.assignment" {
        return control(tx, input, node).await;
    }
    let replayable = op == "admin.assign";
    let (id, server, token) = if replayable {
        let Launch {
            match_id,
            server,
            server_token,
        } = decode(input)?;
        if !server_token.strip_prefix("arena_").is_some_and(|key| {
            key.len() == 64 && key.bytes().all(|c| matches!(c,b'0'..=b'9'|b'a'..=b'f'))
        }) {
            return Err(ApiError::bad());
        }
        (match_id, server, server_token)
    } else {
        let Assignment { match_id, server } = decode(input)?;
        (match_id, server, format!("arena_{}", auth::credential()?))
    };
    check(id)?;
    if !cluster::valid_region(&server) {
        return Err(ApiError::bad());
    }
    game::lock(tx).await?;
    let pair = tx
        .query_opt(
            "SELECT first_id,second_id FROM keldryon.match_state
        JOIN keldryon.match_rules USING(match_id) WHERE match_id=$1 AND state='playing'
        AND ruleset='arena' AND revision=1",
            &[&id],
        )
        .await?
        .ok_or_else(ApiError::conflict)?;
    let first: i64 = pair.try_get(0)?;
    let second: i64 = pair.try_get(1)?;
    let epoch = lease::acquire(tx, first, id, node).await?;
    let digest = Sha256::digest(&token).to_vec();
    if replayable
        && let Some(previous) = tx
            .query_opt(
                "SELECT first_ticket, second_ticket FROM keldryon.arena_dispatch
         JOIN keldryon.match_state USING(match_id)
         WHERE match_id=$1 AND server=$2 AND key_hash=$3 AND replayable
           AND started_at IS NULL AND cancelled_at IS NULL AND state='playing'
           AND issued_at + interval '10 seconds' > statement_timestamp()
           AND first_ticket IS NOT NULL AND second_ticket IS NOT NULL FOR UPDATE OF arena_dispatch",
                &[&id, &server, &digest],
            )
            .await?
    {
        lease::verify(tx, id, node, epoch).await?;
        return Ok(json!({"match_id":id,"first_id":first,"second_id":second,
           "first_ticket":previous.try_get::<_,&str>(0)?,"second_ticket":previous.try_get::<_,&str>(1)?,
           "created":false}));
    }
    let a = ticket()?;
    let b = ticket()?;
    tx.query_opt(
        "UPDATE keldryon.match_rules SET dispatched=true
        WHERE match_id=$1 AND NOT dispatched RETURNING 1",
        &[&id],
    )
    .await?
    .ok_or_else(ApiError::conflict)?;
    tx.query_opt(
        "INSERT INTO keldryon.arena_dispatch(match_id,server,key_hash,first_ticket,second_ticket,replayable)
        SELECT match_id,$2,$3,$4,$5,$6 FROM keldryon.match_state WHERE match_id=$1 AND state='playing'
        ON CONFLICT DO NOTHING RETURNING 1",
        &[&id, &server, &digest, &a, &b,&replayable],
    )
    .await?
    .ok_or_else(ApiError::conflict)?;
    lease::verify(tx, id, node, epoch).await?;
    let mut receipt = json!({"match_id":id,"first_id":first,"second_id":second,"first_ticket":a,"second_ticket":b});
    if replayable {
        receipt["created"] = json!(true);
    } else {
        receipt["server_token"] = json!(token);
    }
    Ok(receipt)
}

pub(super) async fn player(tx: &Transaction<'_>, actor: i64, op: &str, input: Value) -> ApiResult {
    let Key { match_id: id } = decode(input)?;
    check(id)?;
    if op == "match.revision" {
        let r=tx.query_opt("SELECT r.ruleset,r.revision FROM keldryon.matches m JOIN keldryon.match_rules r USING(match_id)
            WHERE m.match_id=$1 AND $2 IN (first_id,second_id)", &[&id,&actor]).await?.ok_or_else(ApiError::missing)?;
        return Ok(json!({"ruleset":r.try_get::<_,&str>(0)?,"revision":r.try_get::<_,i32>(1)?}));
    }
    // Fetching the same seat after a lost reply returns the same ticket.
    // The actual WebSocket admission consumes it exactly once.
    let r = tx
        .query_opt(
            "SELECT server, CASE WHEN first_id=$2 THEN first_ticket ELSE second_ticket END,
            d.issued_at+interval '10 seconds'<=statement_timestamp()
        FROM keldryon.arena_dispatch d JOIN keldryon.match_state USING(match_id)
        WHERE match_id=$1 AND $2 IN (first_id,second_id) AND state='playing'
        AND started_at IS NOT NULL",
            &[&id, &actor],
        )
        .await?
        .ok_or_else(ApiError::missing)?;
    if r.try_get::<_, bool>(2)? {
        return Err(ApiError::new(404, "ticket_expired"));
    }
    Ok(json!({"server":r.try_get::<_,&str>(0)?,"ticket":r.try_get::<_,&str>(1)?}))
}

pub(super) async fn server(
    tx: &Transaction<'_>,
    op: &str,
    input: Value,
    token: Option<&str>,
    node: &str,
) -> ApiResult {
    let (id, result) = match op {
        "server.started" => (decode::<Key>(input)?.match_id, None),
        "server.result" => {
            let out: Outcome = decode(input)?;
            check(out.winner_id)?;
            if !(1..=240).contains(&out.ticks) || !(0..=12_000_000_000).contains(&out.simulation_ns)
            {
                return Err(ApiError::bad());
            }
            (out.match_id, Some(out))
        }
        _ => return Err(ApiError::missing()),
    };
    check(id)?;
    let denied = || ApiError::new(401, "unauthorized");
    let key = token
        .filter(|t| t.starts_with("arena_"))
        .ok_or_else(denied)?;
    let digest = Sha256::digest(key).to_vec();
    game::lock(tx).await?;
    let row=tx.query_opt("SELECT first_id, started_at IS NOT NULL, winner_id IS NOT NULL
        FROM keldryon.arena_dispatch d JOIN keldryon.matches USING(match_id)
        WHERE match_id=$1 AND key_hash=$2 AND d.issued_at>statement_timestamp()-interval '1 hour' FOR UPDATE OF d",
        &[&id,&digest]).await?.ok_or_else(denied)?;
    let started: bool = row.try_get(1)?;
    let finished: bool = row.try_get(2)?;
    if let Some(out) = &result {
        if finished {
            tx.query_opt(
                "SELECT FROM keldryon.arena_results WHERE match_id=$1
                AND winner_id=$2 AND ticks=$3 AND simulation_ns=$4",
                &[&id, &out.winner_id, &out.ticks, &out.simulation_ns],
            )
            .await?
            .ok_or_else(ApiError::conflict)?;
            return Ok(json!({"recorded":false}));
        }
        if !started {
            return Err(ApiError::conflict());
        }
    }
    let epoch = lease::acquire(tx, row.try_get(0)?, id, node).await?;
    let response = if let Some(out) = result {
        tx.query_opt("UPDATE keldryon.match_state SET remaining=0,winner_id=$2,deadline=NULL
            WHERE match_id=$1 AND state='playing' AND $2 IN (first_id,second_id) RETURNING match_id",
            &[&id,&out.winner_id]).await?.ok_or_else(ApiError::conflict)?;
        tx.execute("INSERT INTO keldryon.arena_results(match_id,winner_id,ticks,simulation_ns) VALUES ($1,$2,$3,$4)",
            &[&id,&out.winner_id,&out.ticks,&out.simulation_ns]).await?;
        tx.execute("UPDATE keldryon.arena_dispatch SET first_ticket=NULL,second_ticket=NULL WHERE match_id=$1",&[&id]).await?;
        economy::award(tx, out.winner_id, id).await?;
        json!({"recorded":true})
    } else {
        // The first acknowledgement opens the game window. A retry cannot extend it.
        tx.query_opt(
            "UPDATE keldryon.match_state SET deadline=CASE WHEN $2 THEN deadline
            ELSE date_trunc('milliseconds',statement_timestamp())+interval '25 seconds' END
            WHERE match_id=$1 AND state='playing' RETURNING match_id",
            &[&id, &started],
        )
        .await?
        .ok_or_else(ApiError::conflict)?;
        if !started {
            tx.execute("UPDATE keldryon.arena_dispatch SET started_at=statement_timestamp() WHERE match_id=$1",&[&id]).await?;
        }
        json!({"started":true})
    };
    lease::verify(tx, id, node, epoch).await?;
    Ok(response)
}

// The listener owns this future. Keep cleanup independent of request volume and
// of the heartbeat. Any process can retry a batch after a temporary DB outage.
impl super::Api {
    pub(crate) async fn sweep_dispatches(&self) {
        use tokio::time::{Duration, MissedTickBehavior, interval, timeout};
        let mut tick = interval(Duration::from_secs(1));
        tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            let sweep = async {
                let mut db = self.pool.get().await.ok()?;
                let tx = db.transaction().await.ok()?;
                tx.batch_execute(
                    "SET LOCAL statement_timeout='300ms';
                     SET LOCAL idle_in_transaction_session_timeout='1s';
                     UPDATE keldryon.arena_dispatch SET first_ticket=NULL,second_ticket=NULL
                      WHERE match_id IN (
                        SELECT match_id FROM keldryon.arena_dispatch
                        WHERE first_ticket IS NOT NULL AND issued_at<=statement_timestamp()-interval '10 seconds'
                        ORDER BY issued_at LIMIT 128 FOR UPDATE SKIP LOCKED);
                     DELETE FROM keldryon.request_windows WHERE subject IN (
                        SELECT subject FROM keldryon.request_windows
                        WHERE expires_at<=statement_timestamp()
                        ORDER BY expires_at LIMIT 256 FOR UPDATE SKIP LOCKED);
                     DELETE FROM keldryon.arena_dispatch WHERE match_id IN (
                        SELECT match_id FROM keldryon.arena_dispatch
                        WHERE issued_at<=statement_timestamp()-interval '1 hour'
                        ORDER BY issued_at LIMIT 128 FOR UPDATE SKIP LOCKED)"
                ).await.ok()?;
                tx.commit().await.ok()
            };
            if !matches!(
                timeout(Duration::from_millis(800), sweep).await,
                Ok(Some(()))
            ) {
                tick.reset_after(Duration::from_secs(2));
            }
        }
    }
}
