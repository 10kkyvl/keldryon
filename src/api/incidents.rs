//! A project-local, payload-free history of administrative operations.
use super::{ApiError, ApiResult, decode};
use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};
use tokio_postgres::Transaction;

// Only constant operation names may enter the journal, never a user-chosen path.
pub(super) fn tracked(op: &str) -> bool {
    matches!(
        op,
        "admin.access"
            | "admin.revoke"
            | "admin.grant"
            | "admin.revoke_staff"
            | "admin.drain"
            | "admin.limit"
            | "admin.reserve"
            | "admin.allocate"
            | "admin.assign"
            | "admin.assignment"
            | "admin.identity_proof"
    )
}

pub(super) async fn record(
    tx: &Transaction<'_>,
    op: &str,
    role: &str,
    target: Option<String>,
    result: &ApiResult,
) -> Result<(), ApiError> {
    let outcome = match result {
        Ok(value) if value["changed"] == false || value["created"] == false => "unchanged",
        Ok(_) => "ok",
        Err(error) => error.code,
    };
    // The pair becomes visible together. Neither a failed commit nor a failed
    // journal insert can leave a successful operation without its history.
    tx.execute(
        "WITH operation AS (SELECT gen_random_uuid() AS uuid)
         INSERT INTO keldryon.incidents(operation_id,action,role,target_role,created_at,outcome)
         SELECT uuid,$1,$2,$3,floor(extract(epoch FROM at_time)*1000)::bigint,stage
         FROM operation CROSS JOIN (VALUES
            (1,transaction_timestamp(),'attempt'),(2,statement_timestamp(),$4::text)
         ) AS steps(seq,at_time,stage) ORDER BY seq",
        &[&op, &role, &target, &outcome],
    )
    .await?;
    Ok(())
}

fn present<'de, T: Deserialize<'de>, D: Deserializer<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

const MAX: i64 = 9_007_199_254_740_991;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Filter {
    #[serde(default)]
    after: i64,
    #[serde(default, deserialize_with = "present")]
    action: Option<String>,
    #[serde(default, deserialize_with = "present")]
    operation_id: Option<String>,
    #[serde(default)]
    from_ms: i64,
    #[serde(default, deserialize_with = "present")]
    to_ms: Option<i64>,
}

fn uuid(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

pub(super) async fn page(tx: &Transaction<'_>, input: Value) -> ApiResult {
    let f: Filter = decode(input)?;
    let end = f.to_ms.unwrap_or(MAX);
    if !(0..=MAX).contains(&f.after)
        || !(0..=MAX).contains(&end)
        || !(0..=end).contains(&f.from_ms)
        || f.action.as_deref().is_some_and(|s| !tracked(s))
        || f.operation_id.as_deref().is_some_and(|s| !uuid(s))
    {
        return Err(ApiError::bad());
    }
    let rows = tx
        .query(
            "SELECT id,json_build_object('id',id,'operation_id',operation_id,
                 'action',action,'role',role,'target_role',target_role,
                 'created_at',created_at,'outcome',outcome)
             FROM keldryon.incidents
             WHERE ($1::bigint=0 OR id<$1)
               AND ($2::text IS NULL OR action=$2)
               AND ($3::text IS NULL OR operation_id=$3::text::uuid)
               AND created_at BETWEEN $4 AND $5
             ORDER BY id DESC LIMIT 51",
            &[&f.after, &f.action, &f.operation_id, &f.from_ms, &end],
        )
        .await?;
    let events = rows
        .iter()
        .take(50)
        .map(|r| r.try_get::<_, Value>(1))
        .collect::<Result<Vec<_>, _>>()?;
    let next = if rows.len() > 50 {
        Some(rows[49].try_get::<_, i64>(0)?)
    } else {
        None
    };
    Ok(json!({"events":events,"next":next}))
}
