//! Bounded recovery for the two deterministic counter games.
//! Reads verify one MVCC snapshot. Only a fenced move can advance the game.
use super::{
    ApiError,
    rules::{Ruleset, Turn},
};
use serde::{Deserialize, Serialize};
use tokio_postgres::{Row, Transaction};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Counter {
    format: i32,
    match_id: i64,
    first_id: i64,
    second_id: i64,
    turn_seconds: i32,
    ruleset: Ruleset,
    revision: i32,
    version: i32,
    remaining: i32,
    last_take: i32,
    deadline_ms: Option<i64>,
    winner_id: Option<i64>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Command {
    match_id: i64,
    version: i32,
    actor: i64,
    take: i32,
    played_ms: i64,
}

impl Counter {
    fn apply(&self, actor: i64, take: i32, now_ms: i64) -> Option<i32> {
        let turn = Turn {
            actor,
            next: if self.version % 2 == 0 {
                self.first_id
            } else {
                self.second_id
            },
            remaining: self.remaining,
            last_take: self.last_take,
            now_ms,
            deadline_ms: self.deadline_ms?,
        };
        self.ruleset.apply(self.revision, turn, take)
    }

    // One deterministic transition for replay and the live checkpoint. Use
    // the database time of the write, independent of response latency.
    fn advance(&mut self, cmd: &Command, retired: bool) -> Option<()> {
        if cmd.match_id != self.match_id
            || cmd.version != self.version + 1
            || self.winner_id.is_some()
        {
            return None;
        }
        self.remaining = if retired {
            // All counter revisions share the same recorded arithmetic. An expired
            // game can be inspected after its handler is removed, never resumed.
            let actor = if self.version % 2 == 0 {
                self.first_id
            } else {
                self.second_id
            };
            if cmd.actor != actor
                || cmd.played_ms >= self.deadline_ms?
                || !(1..=3).contains(&cmd.take)
                || cmd.take >= self.remaining
            {
                return None;
            }
            self.remaining - cmd.take
        } else {
            self.apply(cmd.actor, cmd.take, cmd.played_ms)?
        };
        self.version = cmd.version;
        self.last_take = cmd.take;
        if self.remaining == 0 {
            self.winner_id = Some(cmd.actor);
            self.deadline_ms = None;
        } else {
            self.deadline_ms = Some(
                cmd.played_ms
                    .checked_add(i64::from(self.turn_seconds) * 1000)?,
            );
        }
        Some(())
    }

    fn checkpoint(&self) -> bool {
        self.winner_id.is_some() || self.version % 4 == 0
    }

    pub(super) async fn record(
        mut self,
        tx: &Transaction<'_>,
        actor: i64,
        take: i32,
        played_ms: i64,
    ) -> Result<(), ApiError> {
        let command = Command {
            match_id: self.match_id,
            version: self.version + 1,
            actor,
            take,
            played_ms,
        };
        self.advance(&command, false)
            .ok_or_else(ApiError::unavailable)?;
        if self.checkpoint() {
            // Do not copy the mutable projection. The response check must
            // detect drift there even on a compaction or a winning move.
            let body = serde_json::to_value(&self).map_err(|_| ApiError::unavailable())?;
            tx.execute(
                "UPDATE keldryon.match_snapshots SET body=$2::jsonb,
                 checksum=sha256(convert_to(($2::jsonb)::text,'UTF8')) WHERE match_id=$1",
                &[&self.match_id, &body],
            )
            .await?;
            tx.execute(
                "DELETE FROM keldryon.match_commands WHERE match_id=$1",
                &[&self.match_id],
            )
            .await?;
        } else {
            let body = serde_json::to_value(command).map_err(|_| ApiError::unavailable())?;
            tx.execute(
                "INSERT INTO keldryon.match_commands
                 VALUES ($1,$2,$3::jsonb,sha256(convert_to(($3::jsonb)::text,'UTF8')))",
                &[&self.match_id, &self.version, &body],
            )
            .await?;
        }
        Ok(())
    }

    pub(super) fn play(&self, row: &Row, actor: i64, take: i32) -> Result<i32, ApiError> {
        if self.revision != row.try_get::<_, i32>("revision")? {
            return Err(ApiError::unavailable());
        }
        self.apply(actor, take, row.try_get("now_ms")?)
            .ok_or_else(ApiError::conflict)
    }
}

fn recover(row: &Row) -> Result<Option<Counter>, ApiError> {
    let ruleset: &str = row.try_get("ruleset")?;
    let started =
        row.try_get::<_, bool>("first_ready")? && row.try_get::<_, bool>("second_ready")?;
    if !started || ruleset == "arena" {
        if row.try_get::<_, bool>("has_snapshot")? {
            return Err(ApiError::unavailable());
        }
        return Ok(None);
    }
    let mut game: Counter =
        serde_json::from_value(row.try_get("snapshot")?).map_err(|_| ApiError::unavailable())?;
    // Preserve read-only access to a committed state when the installed
    // server lacks a handler for the current pin. A move always requires
    // an exact match. Two different known revisions indicate corruption.
    let revision = row.try_get::<_, i32>("revision")?;
    let retired = !game.ruleset.supports(game.revision);
    let archived = matches!(row.try_get::<_, &str>("state")?, "finished" | "expired");
    if game.format != 1
        || game.match_id != row.try_get::<_, i64>("match_id")?
        || game.first_id != row.try_get::<_, i64>("first_id")?
        || game.second_id != row.try_get::<_, i64>("second_id")?
        || game.turn_seconds != row.try_get::<_, i32>("turn_seconds")?
        || game.ruleset.key() != ruleset
        || (retired && !archived)
        || ((archived || game.ruleset.supports(revision)) && game.revision != revision)
        || (game.version == 0 && (game.remaining != 12 || game.last_take != 0))
        || !(0..=12).contains(&game.version)
        || !(0..=12).contains(&game.remaining)
        || !(0..=3).contains(&game.last_take)
    {
        return Err(ApiError::unavailable());
    }
    let commands: Vec<Command> =
        serde_json::from_value(row.try_get("commands")?).map_err(|_| ApiError::unavailable())?;
    for command in commands {
        game.advance(&command, retired)
            .ok_or_else(ApiError::unavailable)?;
        if game.checkpoint() {
            return Err(ApiError::unavailable());
        }
    }
    // Operators can expire a game early. Such a row cannot be resumed.
    if game.version != row.try_get::<_, i32>("version")?
        || game.remaining != row.try_get::<_, i32>("remaining")?
        || game.last_take != row.try_get::<_, i32>("last_take")?
        || game.winner_id != row.try_get::<_, Option<i64>>("winner_id")?
        || (row.try_get::<_, &str>("state")? != "expired"
            && game.deadline_ms != row.try_get::<_, Option<i64>>("expires_at")?)
    {
        return Err(ApiError::unavailable());
    }
    Ok((!retired).then_some(game))
}

pub(super) async fn load(
    tx: &Transaction<'_>,
    actor: i64,
    match_id: i64,
) -> Result<(Row, Option<Counter>), ApiError> {
    // Never drop a malformed row from the aggregate: a null item fails decoding.
    let row = tx.query_opt(
        "SELECT m.*, r.ruleset, r.revision,
            (extract(epoch FROM m.deadline) * 1000)::bigint AS expires_at,
            floor(extract(epoch FROM statement_timestamp()) * 1000)::bigint AS now_ms,
            CASE WHEN state='playing' AND r.ruleset <> 'arena' THEN next_id END AS turn_id,
            s.match_id IS NOT NULL AS has_snapshot,
            CASE WHEN s.checksum=sha256(convert_to(s.body::text,'UTF8')) THEN s.body END AS snapshot,
            to_jsonb(ARRAY(SELECT CASE WHEN c.checksum=sha256(convert_to(c.body::text,'UTF8'))
                       AND c.body->'version'=to_jsonb(c.version) THEN c.body END
                  FROM keldryon.match_commands c WHERE c.match_id=m.match_id
                  ORDER BY c.version)) AS commands
         FROM keldryon.match_state m LEFT JOIN keldryon.match_rules r USING(match_id)
         LEFT JOIN keldryon.match_snapshots s USING(match_id)
         WHERE m.match_id=$1 AND $2 IN (m.first_id, m.second_id)
           AND NOT EXISTS (SELECT FROM keldryon.team_games WHERE match_id=$1)",
        &[&match_id, &actor],
    ).await?.ok_or_else(ApiError::missing)?;
    let counter = recover(&row)?;
    Ok((row, counter))
}

pub(super) async fn start(tx: &Transaction<'_>, id: i64) -> Result<(), ApiError> {
    tx.execute(
        "INSERT INTO keldryon.match_snapshots
         SELECT match_id, body, sha256(convert_to(body::text, 'UTF8'))
         FROM keldryon.counter_frame WHERE match_id=$1",
        &[&id],
    )
    .await?;
    Ok(())
}
