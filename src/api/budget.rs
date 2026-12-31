//! Per-database capacity reservations. No payments, external provisioning or client-supplied prices.
use super::{ApiError, ApiResult, decode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_postgres::Transaction;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    revision: i64,
    enabled: bool,
    cap_cents: i32,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Allocation {
    plan: String,
    units: i32,
    storage_gib: i32,
    egress_gib: i32,
    backup_gib: i32,
    ha: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reserve {
    revision: i64,
    period: String,
    request_id: String,
    allocation: Allocation,
    expected_cents: i32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    #[serde(default)]
    after: i64,
}

#[derive(Serialize)]
struct Quote {
    cpu_cents: i32,
    memory_cents: i32,
    db_cents: i32,
    storage_cents: i32,
    egress_cents: i32,
    backup_cents: i32,
    ha_cents: i32,
    total_cents: i32,
    cpu_milli: i32,
    memory_mib: i32,
    slots: i32,
}

fn quote(a: &Allocation) -> Result<Quote, ApiError> {
    if !(1..=100).contains(&a.units)
        || [a.storage_gib, a.egress_gib, a.backup_gib]
            .iter()
            .any(|v| !(0..=100_000).contains(v))
    {
        return Err(ApiError::bad());
    }
    // Illustrative monthly resource blocks. At most 3,100,000 cents per reservation.
    let (cpu, memory, db, cores, ram, slots) = match a.plan.as_str() {
        "shared" => (300, 150, 100, 250, 512, 1),
        "dedicated" => (6000, 2400, 600, 2000, 8192, 4),
        _ => return Err(ApiError::bad()),
    };
    let base = (cpu + memory + db) * a.units;
    let standby = if a.ha { base } else { 0 };
    let storage = 8 * a.storage_gib;
    let traffic = 2 * a.egress_gib;
    let backup = 3 * a.backup_gib;
    Ok(Quote {
        cpu_cents: cpu * a.units,
        memory_cents: memory * a.units,
        db_cents: db * a.units,
        storage_cents: storage,
        egress_cents: traffic,
        backup_cents: backup,
        ha_cents: standby,
        total_cents: base + standby + storage + traffic + backup,
        cpu_milli: cores * a.units,
        memory_mib: ram * a.units,
        slots: slots * a.units,
    })
}

struct Budget {
    period: String,
    revision: i64,
    enabled: bool,
    cap: i32,
    reserved: i32,
    slots: i32,
    active: i64,
}

impl Budget {
    async fn read(tx: &Transaction<'_>) -> Result<Self, ApiError> {
        let row = tx
            .query_one(
                "SELECT *, (SELECT count(*) FROM keldryon.matches
               WHERE deadline > statement_timestamp()) AS active
             FROM keldryon.budget_current",
                &[],
            )
            .await?;
        Ok(Self {
            period: row.try_get("period")?,
            revision: row.try_get("revision")?,
            enabled: row.try_get("enabled")?,
            cap: row.try_get("cap_cents")?,
            reserved: row.try_get("reserved_cents")?,
            slots: row.try_get("slots")?,
            active: row.try_get("active")?,
        })
    }

    fn summary(&self) -> Value {
        let threshold = if self.enabled {
            [100, 90, 70]
                .into_iter()
                .find(|level| i64::from(self.reserved) * 100 >= i64::from(self.cap) * level)
                .unwrap_or(0)
        } else {
            0
        };
        json!({"period":self.period,"revision":self.revision,"enabled":self.enabled,
            "cap_cents":self.cap,"reserved_cents":self.reserved,"remaining_cents":self.cap-self.reserved,
            "threshold":threshold,"slots":self.slots,"active":self.active})
    }

    async fn record(
        &self,
        tx: &Transaction<'_>,
        request: Option<&str>,
        delta: i32,
        details: Value,
    ) -> Result<i64, ApiError> {
        let kind = if request.is_some() {
            "reserve"
        } else {
            "limit"
        };
        let row = tx
            .query_one(
                "INSERT INTO keldryon.budget_events(period, revision, kind, request_id, enabled,
                cap_cents, delta_cents, reserved_cents, slots, details)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10) RETURNING id",
                &[
                    &self.period,
                    &self.revision,
                    &kind,
                    &request,
                    &self.enabled,
                    &self.cap,
                    &delta,
                    &self.reserved,
                    &self.slots,
                    &details,
                ],
            )
            .await?;
        Ok(row.try_get(0)?)
    }
}

fn valid_revision(revision: i64) -> Result<(), ApiError> {
    if (0..=9_007_199_254_740_991).contains(&revision) {
        Ok(())
    } else {
        Err(ApiError::bad())
    }
}

async fn limit(tx: &Transaction<'_>, policy: Policy) -> ApiResult {
    valid_revision(policy.revision)?;
    if !(0..=100_000_000).contains(&policy.cap_cents) {
        return Err(ApiError::bad());
    }
    super::game::lock(tx).await?;
    let mut b = Budget::read(tx).await?;
    if b.revision != policy.revision || policy.cap_cents < b.reserved {
        return Err(ApiError::conflict());
    }
    if b.enabled != policy.enabled || b.cap != policy.cap_cents {
        b.enabled = policy.enabled;
        b.cap = policy.cap_cents;
        b.revision = tx
            .query_one(
                "UPDATE keldryon.budget_policy SET enabled=$1,cap_cents=$2,revision=revision+1
            WHERE singleton RETURNING revision",
                &[&b.enabled, &b.cap],
            )
            .await?
            .try_get(0)?;
        b.record(tx, None, 0, json!({})).await?;
    }
    Ok(b.summary())
}

async fn reserve(tx: &Transaction<'_>, r: Reserve) -> ApiResult {
    valid_revision(r.revision)?;
    if !(1..=64).contains(&r.request_id.len())
        || !r
            .request_id
            .bytes()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'-' | b'_'))
        || r.period.len() != 7
        || !r.period.bytes().enumerate().all(|(i, c)| {
            if i == 4 {
                c == b'-'
            } else {
                c.is_ascii_digit()
            }
        })
    {
        return Err(ApiError::bad());
    }
    // The ASCII and separator check above guarantees a valid byte boundary.
    if !("01"..="12").contains(&&r.period[5..]) {
        return Err(ApiError::bad());
    }
    let price = quote(&r.allocation)?;
    super::game::lock(tx).await?;
    // Replay the original receipt even after a policy change or new month.
    let previous = tx
        .query_opt(
            "SELECT id, period, revision, delta_cents, details
         FROM keldryon.budget_events WHERE request_id = $1",
            &[&r.request_id],
        )
        .await?;
    if let Some(row) = previous {
        let details: Value = row.try_get("details")?;
        if row.try_get::<_, &str>("period")? != r.period
            || row.try_get::<_, i64>("revision")? != r.revision
            || row.try_get::<_, i32>("delta_cents")? != r.expected_cents
            || details["allocation"] != json!(r.allocation)
        {
            return Err(ApiError::conflict());
        }
        return Ok(
            json!({"id":row.try_get::<_,i64>("id")?,"period":r.period,"request_id":r.request_id,
            "amount_cents":r.expected_cents,"slots_added":details["quote"]["slots"]}),
        );
    }
    let mut b = Budget::read(tx).await?;
    if !b.enabled
        || b.revision != r.revision
        || b.period != r.period
        || price.total_cents != r.expected_cents
    {
        return Err(ApiError::conflict());
    }
    if price.total_cents > b.cap - b.reserved {
        return Err(ApiError::new(409, "budget_exceeded"));
    }
    b.reserved += price.total_cents;
    b.slots += price.slots;
    let id = b
        .record(
            tx,
            Some(&r.request_id),
            price.total_cents,
            json!({"allocation":r.allocation,"quote":price}),
        )
        .await?;
    Ok(json!({"id":id,"period":r.period,"request_id":r.request_id,
        "amount_cents":price.total_cents,"slots_added":price.slots}))
}

async fn statement(tx: &Transaction<'_>, page: Page) -> ApiResult {
    valid_revision(page.after)?;
    let rows=tx.query(
        "SELECT to_jsonb(e) || jsonb_build_object('created_at',floor(extract(epoch FROM created_at))::bigint)
         FROM keldryon.budget_events e WHERE id>$1 ORDER BY id LIMIT 51", &[&page.after]).await?;
    let events: Vec<Value> = rows
        .iter()
        .take(50)
        .map(|r| r.try_get(0))
        .collect::<Result<_, _>>()?;
    let next = if rows.len() > 50 {
        &events[49]["id"]
    } else {
        &Value::Null
    };
    Ok(json!({"events":events,"next":next}))
}

pub(super) async fn handle(tx: &Transaction<'_>, op: &str, input: Value) -> ApiResult {
    match op {
        "admin.budget" => {
            decode::<Empty>(input)?;
            Ok(Budget::read(tx).await?.summary())
        }
        "admin.limit" => limit(tx, decode(input)?).await,
        "admin.quote" => Ok(json!(quote(&decode(input)?)?)),
        "admin.reserve" => reserve(tx, decode(input)?).await,
        "admin.statement" => statement(tx, decode(input)?).await,
        _ => Err(ApiError::missing()),
    }
}
