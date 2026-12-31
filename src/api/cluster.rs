//! Optional per-project worker registry, independent of guest socket identity.
use super::{Api, ApiError, ApiResult, decode, game};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{env, time::Duration};
use tokio::time::timeout;
use tokio_postgres::Transaction;

#[derive(Clone)]
pub(super) struct Config {
    name: String,
    region: String,
    slots: i32,
}

fn label(value: &str, max: usize) -> bool {
    value.len() <= max
        && value.starts_with(|c: char| c.is_ascii_lowercase())
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

pub(super) fn valid_region(region: &str) -> bool {
    label(region, 16)
}

impl Config {
    pub(super) fn from_env() -> Result<Option<Self>, &'static str> {
        let vars = [
            "KELDRYON_NODE_NAME",
            "KELDRYON_NODE_REGION",
            "KELDRYON_NODE_SLOTS",
        ]
        .map(env::var_os);
        if vars.iter().all(Option::is_none) {
            return Ok(None);
        }
        let error = "invalid node configuration";
        let [name, region, slots] = vars.map(|v| v.and_then(|s| s.into_string().ok()));
        let name = name.ok_or(error)?;
        let region = region.ok_or(error)?;
        let slots: i32 = slots.ok_or(error)?.parse().map_err(|_| error)?;
        if !label(&name, 32) || !valid_region(&region) || !(1..=10000).contains(&slots) {
            return Err(error);
        }
        Ok(Some(Self {
            name,
            region,
            slots,
        }))
    }
}

pub(super) async fn register(
    tx: &Transaction<'_>,
    node: &str,
    config: &Config,
) -> Result<(), ApiError> {
    game::lock(tx).await?;
    // A replacement fences the old process, including delayed pulses. A
    // deliberate drain remains in force across a restart until explicit resume.
    tx.query_opt(
        "INSERT INTO keldryon.cluster_nodes AS n(name,region,slots,node,expires_at)
         SELECT $1,$2,$3,$4,date_trunc('milliseconds',statement_timestamp()) + interval '3 seconds'
         WHERE EXISTS (SELECT FROM keldryon.cluster_nodes WHERE name=$1)
            OR (SELECT count(*) FROM keldryon.cluster_nodes) < 128
         ON CONFLICT (name) DO UPDATE SET generation=n.generation+1, node=excluded.node,
           region=excluded.region, slots=excluded.slots, expires_at=excluded.expires_at
         RETURNING generation",
        &[&config.name, &config.region, &config.slots, &node],
    )
    .await?
    .ok_or_else(ApiError::unavailable)?;
    Ok(())
}

impl Api {
    pub(crate) fn clustered(&self) -> bool {
        self.cluster.is_some()
    }

    pub(crate) async fn heartbeat(&self) -> bool {
        let renew = async {
            let mut conn = self.pool.get().await.ok()?;
            let tx = conn.transaction().await.ok()?;
            tx.batch_execute(
                "SET LOCAL statement_timeout='300ms';
                 SET LOCAL idle_in_transaction_session_timeout='1s'",
            )
            .await
            .ok()?;
            // Recheck time after the row lock, so even a delayed renewal
            // cannot bring a vanished worker back after expiry.
            tx.query_opt(
                "SELECT 1 FROM keldryon.cluster_nodes WHERE node=$1 FOR UPDATE",
                &[&&*self.node],
            )
            .await
            .ok()??;
            tx.query_opt(
                "UPDATE keldryon.cluster_nodes
                 SET expires_at=date_trunc('milliseconds',statement_timestamp())+interval '3 seconds'
                 WHERE node=$1 AND expires_at > statement_timestamp() RETURNING 1",
                &[&&*self.node],
            ).await.ok()??;
            tx.commit().await.ok()
        };
        matches!(
            timeout(Duration::from_millis(450), renew).await,
            Ok(Some(()))
        )
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Drain {
    name: String,
    generation: i64,
    seconds: i32,
}

pub(super) async fn handle(tx: &Transaction<'_>, op: &str, input: Value) -> ApiResult {
    let target = if op == "admin.drain" {
        let Drain {
            name,
            generation,
            seconds,
        } = decode(input)?;
        if !label(&name, 32)
            || !(1..=9_007_199_254_740_991).contains(&generation)
            || !(0..=86400).contains(&seconds)
        {
            return Err(ApiError::bad());
        }
        game::lock(tx).await?;
        tx.query_opt(
            "UPDATE keldryon.cluster_nodes SET drain_until =
               CASE WHEN $3::integer > 0 THEN coalesce(drain_until,
                    date_trunc('milliseconds',statement_timestamp())+$3 * interval '1 second') END
             WHERE name=$1 AND generation=$2 RETURNING name",
            &[&name, &generation, &seconds],
        )
        .await?
        .ok_or_else(ApiError::conflict)?;
        Some(name)
    } else {
        decode::<Empty>(input)?;
        None
    };
    let mut nodes = tx.query(
        "SELECT json_build_object('name',name,'region',region,'node',node,'generation',generation,
                  'slots',slots,'active',active,'free',free,'alive',alive,
                  'expires_at',(extract(epoch FROM expires_at)*1000)::bigint,
                  'drain_until',(extract(epoch FROM drain_until)*1000)::bigint,
                  'overdue',active > 0 AND coalesce(drain_until <= statement_timestamp(),false))
         FROM keldryon.cluster_capacity WHERE $1::text IS NULL OR name=$1 ORDER BY name",
        &[&target],
    ).await?.iter().map(|r| r.try_get::<_,Value>(0)).collect::<Result<Vec<_>,_>>()?;
    if target.is_some() {
        nodes.pop().ok_or_else(ApiError::missing)
    } else {
        Ok(json!({"nodes": nodes}))
    }
}
