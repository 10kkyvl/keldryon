use super::{
    ApiError, ApiResult, DeleteObject, Key, MAX_INTEGER, PutObject, decode, lock_owner, valid_name,
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use tokio_postgres::Transaction;

const MAX_KEYS: usize = 8;
const MAX_DATA_BYTES: usize = 8192;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Batch {
    request_id: String,
    puts: Vec<PutObject>,
    #[serde(default)]
    deletes: Vec<DeleteObject>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Read {
    owner_id: i64,
    names: Vec<String>,
}

fn validate(request: &Batch, actor: i64) -> Result<(), ApiError> {
    if request.request_id.len() != 32
        || !request
            .request_id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        || !(1..=MAX_KEYS).contains(&(request.puts.len() + request.deletes.len()))
    {
        return Err(ApiError::bad());
    }
    let mut names = HashSet::new();
    let mut check = |owner_id, name: &str| {
        let key = Key::object(owner_id, name.to_owned())?;
        key.require_owner(actor)?;
        if !names.insert(key.name) {
            return Err(ApiError::bad());
        }
        Ok(())
    };
    let mut size = 0;
    for put in &request.puts {
        check(put.owner_id, &put.name)?;
        size += serde_json::to_vec(&put.data)
            .map_err(|_| ApiError::bad())?
            .len();
        if size > MAX_DATA_BYTES {
            return Err(ApiError::bad());
        }
    }
    for delete in &request.deletes {
        check(delete.owner_id, &delete.name)?;
    }
    Ok(())
}

pub(super) async fn write(tx: &Transaction<'_>, actor: i64, input: Value) -> ApiResult {
    // Serde also accepts positional arrays for nested structs. The RPC requires objects.
    for field in ["puts", "deletes"] {
        if input[field]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| !item.is_object()))
        {
            return Err(ApiError::bad());
        }
    }
    let digest = Sha256::digest(serde_json::to_vec(&input).map_err(|_| ApiError::bad())?).to_vec();
    let request: Batch = decode(input)?;
    validate(&request, actor)?;
    let id = request.request_id;

    // Acquire a single owner lock before any object lock, in either input order.
    // A queued retry must see the previous writer's committed receipt.
    lock_owner(tx, actor).await?;
    if let Some(row) = tx
        .query_opt(
            "SELECT request_hash, versions FROM keldryon.object_receipts
         WHERE owner_id = $1 AND request_id = $2",
            &[&actor, &id],
        )
        .await?
    {
        if row.try_get::<_, Vec<u8>>(0)? != digest {
            return Err(ApiError::conflict());
        }
        let versions: Vec<i64> = row.try_get(1)?;
        return Ok(json!({"request_id": id, "versions": versions}));
    }

    // Free slots first. A failed CAS or quota check rolls back the entire transaction.
    for delete in request.deletes {
        Key::object(delete.owner_id, delete.name)?
            .delete(tx, actor, delete.version)
            .await?;
    }
    let mut versions = Vec::with_capacity(request.puts.len());
    for put in request.puts {
        let key = Key::object(put.owner_id, put.name)?;
        versions.push(
            key.put_version(tx, actor, put.version, &put.data, put.public_read)
                .await?,
        );
    }
    tx.execute(
        "INSERT INTO keldryon.object_receipts(owner_id, request_id, request_hash, versions)
         VALUES ($1, $2, $3, $4)",
        &[&actor, &id, &digest, &versions],
    )
    .await?;
    Ok(json!({"request_id": id, "versions": versions}))
}

pub(super) async fn read(tx: &Transaction<'_>, actor: i64, input: Value) -> ApiResult {
    let Read { owner_id, names } = decode(input)?;
    let mut seen = HashSet::new();
    if !(1..=MAX_INTEGER).contains(&owner_id)
        || !(1..=MAX_KEYS).contains(&names.len())
        || names
            .iter()
            .any(|name| !valid_name(name) || !seen.insert(name))
    {
        return Err(ApiError::bad());
    }
    // One statement gives one snapshot even if a writer commits during the read.
    let rows = tx
        .query(
            "SELECT name, version, data, public_read FROM keldryon.player_data
         WHERE owner_id = $1 AND name = ANY($2::text[]) AND (owner_id = $3 OR public_read)
         ORDER BY array_position($2::text[], name)",
            &[&owner_id, &names, &actor],
        )
        .await?;
    if rows.len() != names.len() {
        return Err(ApiError::missing());
    }
    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        let key = Key {
            owner_id,
            name: row.try_get(0)?,
        };
        items.push(key.record(row.try_get(1)?, row.try_get(2)?, row.try_get(3)?));
    }
    Ok(json!({"items": items}))
}
