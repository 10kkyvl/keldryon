mod batch;

use super::{ApiError, ApiResult, decode};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_postgres::Transaction;

const MAX_INTEGER: i64 = 9_007_199_254_740_991;
const MAX_OBJECTS: i64 = 128;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    owner_id: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PutProfile {
    owner_id: i64,
    version: i64,
    data: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteProfile {
    owner_id: i64,
    version: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Object {
    owner_id: i64,
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PutObject {
    owner_id: i64,
    name: String,
    version: i64,
    data: Value,
    #[serde(default)]
    public_read: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteObject {
    owner_id: i64,
    name: String,
    version: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct List {
    owner_id: i64,
    #[serde(default)]
    after: String,
    #[serde(default = "page_size")]
    limit: i64,
}

fn page_size() -> i64 {
    20
}

fn valid_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

fn valid_data(data: &Value, depth: usize) -> bool {
    match data {
        Value::Object(fields) => depth < 16 && fields.values().all(|v| valid_data(v, depth + 1)),
        Value::Array(items) => depth < 16 && items.iter().all(|v| valid_data(v, depth + 1)),
        Value::Number(n) => n.as_f64().is_some_and(|v| v.abs() <= MAX_INTEGER as f64),
        _ => true,
    }
}

async fn lock_owner(tx: &Transaction<'_>, actor: i64) -> Result<(), ApiError> {
    tx.query_one(
        "SELECT id FROM keldryon.accounts WHERE id = $1 FOR NO KEY UPDATE",
        &[&actor],
    )
    .await?;
    Ok(())
}

struct Key {
    owner_id: i64,
    // Empty only for profile operations.
    name: String,
}

impl Key {
    fn profile(actor: i64, owner_id: i64) -> Result<Self, ApiError> {
        let key = Self {
            owner_id,
            name: String::new(),
        };
        key.require_owner(actor)?;
        Ok(key)
    }

    fn object(owner_id: i64, name: String) -> Result<Self, ApiError> {
        if !(1..=MAX_INTEGER).contains(&owner_id) || !valid_name(&name) {
            return Err(ApiError::bad());
        }
        Ok(Self { owner_id, name })
    }

    fn require_owner(&self, actor: i64) -> Result<(), ApiError> {
        if !(1..=MAX_INTEGER).contains(&self.owner_id) {
            return Err(ApiError::bad());
        }
        if self.owner_id != actor {
            return Err(ApiError::forbidden());
        }
        Ok(())
    }

    fn record(self, version: i64, data: Value, public_read: bool) -> Value {
        let mut result = json!({"owner_id": self.owner_id, "version": version});
        result["data"] = data;
        if !self.name.is_empty() {
            result["name"] = Value::String(self.name);
            result["public_read"] = Value::Bool(public_read);
        }
        result
    }

    async fn get(self, tx: &Transaction<'_>, actor: i64) -> ApiResult {
        let row = tx
            .query_opt(
                "SELECT version, data, public_read FROM keldryon.player_data
             WHERE owner_id = $1 AND name = $2 AND (owner_id = $3 OR public_read)",
                &[&self.owner_id, &self.name, &actor],
            )
            .await?
            .ok_or_else(ApiError::missing)?;
        Ok(self.record(row.try_get(0)?, row.try_get(1)?, row.try_get(2)?))
    }

    async fn put(
        self,
        tx: &Transaction<'_>,
        actor: i64,
        version: i64,
        data: Value,
        public_read: bool,
    ) -> ApiResult {
        let next = self
            .put_version(tx, actor, version, &data, public_read)
            .await?;
        Ok(self.record(next, data, public_read))
    }

    async fn put_version(
        &self,
        tx: &Transaction<'_>,
        actor: i64,
        version: i64,
        data: &Value,
        public_read: bool,
    ) -> Result<i64, ApiError> {
        self.require_owner(actor)?;
        if !(0..=MAX_INTEGER).contains(&version)
            || (self.name.is_empty() && !data.is_object())
            || !valid_data(data, 0)
            || serde_json::to_vec(data).map_err(|_| ApiError::bad())?.len() > 4096
        {
            return Err(ApiError::bad());
        }
        let row = if version == 0 {
            // A separate statement after the lock sees the preceding creator's commit.
            lock_owner(tx, actor).await?;
            if !self.name.is_empty() {
                let quota = tx
                    .query_one(
                        "SELECT count(*), bool_or(name = $2) FROM keldryon.player_data
                     WHERE owner_id = $1 AND name <> ''",
                        &[&actor, &self.name],
                    )
                    .await?;
                if quota.try_get::<_, Option<bool>>(1)? == Some(true) {
                    return Err(ApiError::conflict());
                }
                if quota.try_get::<_, i64>(0)? >= MAX_OBJECTS {
                    return Err(ApiError::new(409, "object_limit"));
                }
            }
            tx.query_one(
                "INSERT INTO keldryon.player_data (owner_id, name, data, public_read)
                 VALUES ($1, $2, $3, $4) RETURNING version",
                &[&actor, &self.name, data, &public_read],
            )
            .await?
        } else {
            tx.query_opt(
                "UPDATE keldryon.player_data SET data = $3, public_read = $4, version = DEFAULT
                 WHERE owner_id = $1 AND name = $2 AND version = $5 RETURNING version",
                &[&actor, &self.name, data, &public_read, &version],
            )
            .await?
            .ok_or_else(ApiError::conflict)?
        };
        Ok(row.try_get(0)?)
    }

    async fn delete(self, tx: &Transaction<'_>, actor: i64, version: i64) -> ApiResult {
        self.require_owner(actor)?;
        if !(1..=MAX_INTEGER).contains(&version) {
            return Err(ApiError::bad());
        }
        let deleted = tx.execute(
            "DELETE FROM keldryon.player_data WHERE owner_id = $1 AND name = $2 AND version = $3",
            &[&actor, &self.name, &version],
        ).await?;
        if deleted == 0 {
            return Err(ApiError::conflict());
        }
        Ok(json!({"deleted": true}))
    }
}

async fn list(tx: &Transaction<'_>, actor: i64, request: List) -> ApiResult {
    let List {
        owner_id,
        after,
        limit,
    } = request;
    if !(1..=MAX_INTEGER).contains(&owner_id)
        || !(1..=32).contains(&limit)
        || (!after.is_empty() && !valid_name(&after))
    {
        return Err(ApiError::bad());
    }
    let rows = tx
        .query(
            "SELECT name, version, public_read FROM keldryon.player_data
         WHERE owner_id = $1 AND name > $2 AND (owner_id = $3 OR public_read)
         ORDER BY name LIMIT $4",
            &[&owner_id, &after, &actor, &(limit + 1)],
        )
        .await?;
    let mut items = Vec::new();
    let mut next = None;
    for row in rows.iter().take(limit as usize) {
        let name: String = row.try_get(0)?;
        let version: i64 = row.try_get(1)?;
        let public_read: bool = row.try_get(2)?;
        items.push(json!({"name": name, "version": version, "public_read": public_read}));
        if rows.len() > limit as usize && items.len() == limit as usize {
            next = Some(name);
        }
    }
    Ok(json!({"items": items, "next": next}))
}

pub(super) async fn handle(tx: &Transaction<'_>, actor: i64, op: &str, input: Value) -> ApiResult {
    match op {
        "profile.get" => {
            let p: Profile = decode(input)?;
            Key::profile(actor, p.owner_id)?.get(tx, actor).await
        }
        "profile.put" => {
            let p: PutProfile = decode(input)?;
            Key::profile(actor, p.owner_id)?
                .put(tx, actor, p.version, p.data, false)
                .await
        }
        "profile.delete" => {
            let p: DeleteProfile = decode(input)?;
            Key::profile(actor, p.owner_id)?
                .delete(tx, actor, p.version)
                .await
        }
        "object.get" => {
            let p: Object = decode(input)?;
            Key::object(p.owner_id, p.name)?.get(tx, actor).await
        }
        "object.put" => {
            let p: PutObject = decode(input)?;
            Key::object(p.owner_id, p.name)?
                .put(tx, actor, p.version, p.data, p.public_read)
                .await
        }
        "object.delete" => {
            let p: DeleteObject = decode(input)?;
            Key::object(p.owner_id, p.name)?
                .delete(tx, actor, p.version)
                .await
        }
        "object.batch" => batch::write(tx, actor, input).await,
        "object.get_many" => batch::read(tx, actor, input).await,
        "object.list" => list(tx, actor, decode(input)?).await,
        _ => Err(ApiError::missing()),
    }
}
