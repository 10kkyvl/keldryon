//! A short-lived roster, independent of persistent chat groups, lobbies and games.
use super::{ApiError, ApiResult, decode, social};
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
struct Party {
    party_id: i64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    party_id: i64,
    player_id: i64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Leave {
    party_id: i64,
    successor_id: Option<i64>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Confirm {
    party_id: i64,
    revision: i64,
    ready: bool,
}

fn check(id: i64) -> Result<(), ApiError> {
    (1..=9_007_199_254_740_991)
        .contains(&id)
        .then_some(())
        .ok_or_else(ApiError::bad)
}

pub(super) async fn lock(tx: &Transaction<'_>) -> Result<(), ApiError> {
    tx.batch_execute("SELECT pg_advisory_xact_lock(384271,8)")
        .await?;
    Ok(())
}

async fn invalidate(tx: &Transaction<'_>, id: i64) -> Result<(), ApiError> {
    super::team::withdraw(tx, id).await?;
    tx.execute(
        "UPDATE keldryon.parties SET revision=revision+1 WHERE id=$1",
        &[&id],
    )
    .await?;
    tx.execute(
        "UPDATE keldryon.party_members SET confirmed=false WHERE party_id=$1 AND confirmed",
        &[&id],
    )
    .await?;
    Ok(())
}

async fn leave(
    tx: &Transaction<'_>,
    actor: i64,
    id: i64,
    successor: Option<i64>,
) -> Result<bool, ApiError> {
    check(id)?;
    let Some(row) = tx
        .query_opt(
            "DELETE FROM keldryon.party_members m USING keldryon.parties p
         WHERE m.account_id=$1 AND m.party_id=$2 AND m.party_id=p.id RETURNING p.leader_id",
            &[&actor, &id],
        )
        .await?
    else {
        return Ok(false);
    };
    if row.try_get::<_, i64>(0)? == actor {
        if let Some(next) = successor {
            check(next)?;
        }
        let next = tx
            .query_opt(
                "SELECT account_id FROM keldryon.party_members
            WHERE party_id=$1 AND ($2::bigint IS NULL OR account_id=$2) ORDER BY seat LIMIT 1",
                &[&id, &successor],
            )
            .await?;
        if let Some(row) = next {
            let new_leader: i64 = row.try_get(0)?;
            tx.execute(
                "UPDATE keldryon.parties SET leader_id=$2 WHERE id=$1",
                &[&id, &new_leader],
            )
            .await?;
            tx.execute(
                "DELETE FROM keldryon.party_invites WHERE party_id=$1",
                &[&id],
            )
            .await?;
        } else if successor.is_some() {
            return Err(ApiError::conflict());
        } else {
            tx.execute("DELETE FROM keldryon.parties WHERE id=$1", &[&id])
                .await?;
            return Ok(true);
        }
    } else if successor.is_some() {
        return Err(ApiError::forbidden());
    }
    invalidate(tx, id).await?;
    Ok(true)
}

// Disabling an account must also release its only seat and retire its invitations.
pub(super) async fn remove(tx: &Transaction<'_>, actor: i64) -> Result<(), ApiError> {
    lock(tx).await?;
    tx.execute(
        "DELETE FROM keldryon.party_invites WHERE recipient_id=$1",
        &[&actor],
    )
    .await?;
    if let Some(row) = tx
        .query_opt(
            "SELECT party_id FROM keldryon.party_members WHERE account_id=$1",
            &[&actor],
        )
        .await?
    {
        leave(tx, actor, row.try_get(0)?, None).await?;
    }
    Ok(())
}

async fn invite(
    tx: &Transaction<'_>,
    actor: i64,
    Target {
        party_id: id,
        player_id: other,
    }: Target,
) -> ApiResult {
    check(id)?;
    check(other)?;
    if other == actor {
        return Err(ApiError::bad());
    }
    tx.query_opt(
        "SELECT id FROM keldryon.accounts WHERE id=$1 AND NOT disabled FOR KEY SHARE",
        &[&other],
    )
    .await?
    .ok_or_else(ApiError::missing)?;
    lock(tx).await?;
    social::allowed(tx, actor, other).await?;
    tx.query_opt(
        "SELECT id FROM keldryon.parties WHERE id=$1 AND leader_id=$2 AND EXISTS
        (SELECT FROM keldryon.friendships WHERE accepted AND
         ((sender_id=$2 AND recipient_id=$3) OR (sender_id=$3 AND recipient_id=$2)))",
        &[&id, &actor, &other],
    )
    .await?
    .ok_or_else(ApiError::forbidden)?;
    tx.execute(
        "DELETE FROM keldryon.party_invites WHERE (party_id=$1 OR recipient_id=$2)
        AND expires_at<=statement_timestamp()",
        &[&id, &other],
    )
    .await?;
    if tx
        .query_opt(
            "SELECT 1 FROM keldryon.party_invites WHERE party_id=$1 AND recipient_id=$2",
            &[&id, &other],
        )
        .await?
        .is_some()
    {
        return Ok(json!({"changed":false}));
    }
    let n = tx
        .execute(
            "INSERT INTO keldryon.party_invites(party_id,sender_id,recipient_id)
        SELECT id,$2,$3 FROM keldryon.parties WHERE id=$1
          AND capacity>(SELECT count(*) FROM keldryon.party_members WHERE party_id=$1)
          AND NOT EXISTS (SELECT FROM keldryon.party_members WHERE account_id=$3)
          AND (SELECT count(*) FROM keldryon.party_invites WHERE party_id=$1)<16
          AND (SELECT count(*) FROM keldryon.party_invites WHERE recipient_id=$3)<16",
            &[&id, &actor, &other],
        )
        .await?;
    if n == 0 {
        return Err(ApiError::conflict());
    }
    Ok(json!({"changed":true}))
}

async fn accept(tx: &Transaction<'_>, actor: i64, id: i64) -> ApiResult {
    check(id)?;
    if let Some(row) = tx
        .query_opt(
            "SELECT party_id FROM keldryon.party_members WHERE account_id=$1",
            &[&actor],
        )
        .await?
    {
        if row.try_get::<_, i64>(0)? == id {
            return Ok(json!({"changed":false}));
        }
        return Err(ApiError::conflict());
    }
    let row = tx
        .query_opt(
            "SELECT p.leader_id FROM keldryon.party_invites i
        JOIN keldryon.parties p ON p.id=i.party_id AND p.leader_id=i.sender_id
        WHERE party_id=$1 AND recipient_id=$2 AND expires_at>statement_timestamp()",
            &[&id, &actor],
        )
        .await?
        .ok_or_else(ApiError::missing)?;
    social::allowed(tx, actor, row.try_get(0)?).await?;
    let n = tx
        .execute(
            "INSERT INTO keldryon.party_members(party_id,account_id)
        SELECT p.id,$2 FROM keldryon.parties p JOIN keldryon.party_invites i ON i.party_id=p.id
        WHERE p.id=$1 AND i.recipient_id=$2 AND expires_at>statement_timestamp()
          AND capacity>(SELECT count(*) FROM keldryon.party_members WHERE party_id=$1)",
            &[&id, &actor],
        )
        .await?;
    if n == 0 {
        return Err(ApiError::conflict());
    }
    tx.execute(
        "DELETE FROM keldryon.party_invites WHERE recipient_id=$1",
        &[&actor],
    )
    .await?;
    invalidate(tx, id).await?;
    Ok(json!({"changed":true}))
}

pub(super) async fn handle(tx: &Transaction<'_>, actor: i64, op: &str, input: Value) -> ApiResult {
    if op == "party.invite" {
        return invite(tx, actor, decode(input)?).await;
    }
    lock(tx).await?;
    match op {
        "party.create" => {
            let Create { capacity } = decode(input)?;
            if !(2..=8).contains(&capacity) {
                return Err(ApiError::bad());
            }
            let id: i64 = tx
                .query_one(
                    "INSERT INTO keldryon.parties(leader_id,capacity)
                VALUES ($1,$2) RETURNING id",
                    &[&actor, &capacity],
                )
                .await?
                .try_get(0)?;
            tx.execute(
                "INSERT INTO keldryon.party_members(party_id,account_id) VALUES ($1,$2)",
                &[&id, &actor],
            )
            .await?;
            tx.execute(
                "DELETE FROM keldryon.party_invites WHERE recipient_id=$1",
                &[&actor],
            )
            .await?;
            Ok(json!({"party_id":id}))
        }
        "party.get" => {
            decode::<Empty>(input)?;
            let row=tx.query_opt("SELECT json_build_object('party_id',p.id,'leader_id',p.leader_id,
                'capacity',p.capacity,'revision',p.revision,'ready',bool_and(m.confirmed),
                'members',json_agg(json_build_object('id',m.account_id,'confirmed',m.confirmed) ORDER BY seat))
                FROM keldryon.parties p JOIN keldryon.party_members m ON m.party_id=p.id
                WHERE p.id=(SELECT party_id FROM keldryon.party_members WHERE account_id=$1)
                GROUP BY p.id",&[&actor]).await?;
            match row {
                Some(r) => Ok(r.try_get(0)?),
                None => Ok(
                    json!({"party_id":null,"leader_id":null,"revision":null,"capacity":null,"ready":false,"members":[]}),
                ),
            }
        }
        "party.invitations" => {
            decode::<Empty>(input)?;
            let row = tx
                .query_one(
                    "SELECT coalesce(json_agg(json_build_object('party_id',party_id,
                'leader_id',sender_id,'expires_at',floor(extract(epoch FROM expires_at))::bigint)
                ORDER BY party_id),'[]'::json) FROM keldryon.party_invites
                WHERE recipient_id=$1 AND expires_at>statement_timestamp()",
                    &[&actor],
                )
                .await?;
            Ok(json!({"invites":row.try_get::<_,Value>(0)?}))
        }
        "party.accept" => {
            let Party { party_id } = decode(input)?;
            accept(tx, actor, party_id).await
        }
        "party.decline" => {
            let Party { party_id } = decode(input)?;
            check(party_id)?;
            let n = tx
                .execute(
                    "DELETE FROM keldryon.party_invites WHERE party_id=$1 AND recipient_id=$2",
                    &[&party_id, &actor],
                )
                .await?;
            Ok(json!({"changed":n>0}))
        }
        "party.leave" => {
            // Only omission requests automatic succession.
            if input.get("successor_id").is_some_and(Value::is_null) {
                return Err(ApiError::bad());
            }
            let Leave {
                party_id,
                successor_id,
            } = decode(input)?;
            Ok(json!({"changed":leave(tx,actor,party_id,successor_id).await?}))
        }
        "party.confirm" => {
            let Confirm {
                party_id,
                revision,
                ready,
            } = decode(input)?;
            check(party_id)?;
            check(revision)?;
            let row = tx
                .query_opt(
                    "SELECT confirmed FROM keldryon.party_members m JOIN keldryon.parties p
                ON p.id=m.party_id WHERE p.id=$1 AND p.revision=$2 AND m.account_id=$3",
                    &[&party_id, &revision, &actor],
                )
                .await?
                .ok_or_else(ApiError::conflict)?;
            if row.try_get::<_, bool>(0)? == ready {
                return Ok(json!({"changed":false}));
            }
            if !ready {
                super::team::withdraw(tx, party_id).await?;
            }
            tx.execute(
                "UPDATE keldryon.party_members SET confirmed=$2 WHERE account_id=$1",
                &[&actor, &ready],
            )
            .await?;
            Ok(json!({"changed":true}))
        }
        _ => Err(ApiError::missing()),
    }
}
