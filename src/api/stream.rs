//! Cursor-based inbox delivery. No connection or transaction is held while idle.
use super::{Api, ApiError, ApiResult, auth, decode};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::time::{Instant, timeout_at};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Read {
    after: i64,
}

impl Api {
    async fn inbox_page(&self, token: Option<&str>, after: i64) -> ApiResult {
        let mut conn = self.pool.get().await.map_err(|_| ApiError::unavailable())?;
        let tx = conn.transaction().await?;
        tx.batch_execute(
            "SET LOCAL lock_timeout='1s'; SET LOCAL statement_timeout='1500ms';
                          SET LOCAL idle_in_transaction_session_timeout='1s'",
        )
        .await?;
        let actor = auth::authenticate(&tx, token).await?;
        // IDs are global. An arithmetic gap does not prove a missed notification.
        let rows = tx
            .query(
                "SELECT id,jsonb_build_object('id',id,'sender_id',sender_id,
            'kind',kind,'group_id',group_id,'unread',unread)
            FROM keldryon.notifications WHERE recipient_id=$1 ORDER BY id DESC LIMIT 64",
                &[&actor],
            )
            .await?;
        let mut found = after == 0;
        let mut cursor = 0;
        let mut events = Vec::new();
        for row in rows.into_iter().rev() {
            cursor = row.try_get(0)?;
            found |= cursor == after;
            if cursor > after {
                events.push(row.try_get::<_, Value>(1)?);
            }
        }
        tx.commit().await?;
        if !found {
            events.clear();
        }
        Ok(json!({"cursor":cursor, "reset":!found, "events":events}))
    }

    pub(super) async fn wait_inbox(&self, token: Option<&str>, input: Value) -> ApiResult {
        let Read { after } = decode(input)?;
        if !(0..=9_007_199_254_740_991).contains(&after) {
            return Err(ApiError::bad());
        }
        let _permit = self
            .waiters
            .try_acquire()
            .map_err(|_| ApiError::new(429, "rate_limited"))?;
        // Subscribe before the read to avoid missing the read-to-wait race.
        let mut wake = self.inbox.subscribe();
        let limit = Instant::now() + Duration::from_secs(2);
        loop {
            let page = self.inbox_page(token, after).await?;
            if page["reset"] == true || page["cursor"] != after || Instant::now() >= limit {
                return Ok(page);
            }
            // A commit in another process has no local wake-up, so perform
            // one final authenticated read even when the wait times out.
            if timeout_at(limit, wake.changed()).await.is_err() {
                return self.inbox_page(token, after).await;
            }
        }
    }
}
