//! Account relationships, invitation-only groups and bounded private history.
use super::{ApiError, ApiResult, decode};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_postgres::{Row, Transaction};

const MAX_ID: i64 = 9_007_199_254_740_991;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Name {
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Player {
    player_id: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Group {
    group_id: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    group_id: i64,
    player_id: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Message {
    group_id: i64,
    text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct History {
    group_id: i64,
    #[serde(default)]
    after: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Notification {
    id: i64,
}

fn check_id(id: i64) -> Result<(), ApiError> {
    if !(1..=MAX_ID).contains(&id) {
        return Err(ApiError::bad());
    }
    Ok(())
}

fn check_text(text: &str, max: usize) -> Result<(), ApiError> {
    if text.trim().is_empty() || text.len() > max || text.chars().any(char::is_control) {
        return Err(ApiError::bad());
    }
    Ok(())
}

fn items(rows: Vec<Row>) -> Result<Vec<Value>, ApiError> {
    rows.into_iter().map(|row| Ok(row.try_get(0)?)).collect()
}

async fn notify(
    tx: &Transaction<'_>,
    sender: i64,
    recipient: i64,
    kind: &str,
    group: Option<i64>,
) -> Result<(), ApiError> {
    tx.execute(
        "INSERT INTO keldryon.notifications(sender_id,recipient_id,kind,group_id)
         SELECT $1,$2,$3,$4 WHERE NOT EXISTS (
           SELECT 1 FROM keldryon.social_blocks WHERE blocked AND
           ((viewer_id=$1 AND player_id=$2) OR (viewer_id=$2 AND player_id=$1)))",
        &[&sender, &recipient, &kind, &group],
    )
    .await?;
    tx.execute(
        "DELETE FROM keldryon.notifications WHERE id IN
         (SELECT id FROM keldryon.notifications WHERE recipient_id=$1 ORDER BY id DESC OFFSET 64)",
        &[&recipient],
    )
    .await?;
    Ok(())
}

async fn friendship(tx: &Transaction<'_>, actor: i64, other: i64, op: &str) -> ApiResult {
    check_id(other)?;
    if actor == other {
        return Err(ApiError::bad());
    }
    if matches!(op, "friend.request" | "friend.accept") {
        allowed(tx, actor, other).await?;
    }
    let changed = match op {
        "friend.request" => {
            tx.query_opt("SELECT id FROM keldryon.accounts WHERE id=$1 AND NOT disabled FOR KEY SHARE", &[&other])
                .await?.ok_or_else(ApiError::missing)?;
            if let Some(row) = tx.query_opt(
                "SELECT sender_id,accepted FROM keldryon.friendships
                 WHERE (sender_id=$1 AND recipient_id=$2) OR (sender_id=$2 AND recipient_id=$1)",
                &[&actor, &other],
            ).await? {
                if row.try_get::<_, bool>("accepted")? || row.try_get::<_, i64>("sender_id")? != actor {
                    return Err(ApiError::conflict());
                }
                return Ok(json!({"changed":false}));
            }
            for id in [actor, other] {
                let count: i64 = tx.query_one(
                    "SELECT count(*) FROM keldryon.friendships WHERE sender_id=$1 OR recipient_id=$1",
                    &[&id],
                ).await?.try_get(0)?;
                if count >= 64 {
                    return Err(ApiError::conflict());
                }
            }
            tx.execute(
                "INSERT INTO keldryon.friendships(sender_id,recipient_id) VALUES ($1,$2)",
                &[&actor, &other],
            ).await?;
            notify(tx, actor, other, op, None).await?;
            true
        }
        "friend.accept" => {
            let updated = tx.execute(
                "UPDATE keldryon.friendships SET accepted=true
                 WHERE recipient_id=$1 AND sender_id=$2 AND NOT accepted", &[&actor, &other],
            ).await? > 0;
            if updated {
                notify(tx, actor, other, op, None).await?;
            }
            updated
        }
        "friend.decline" => tx.execute(
            "DELETE FROM keldryon.friendships WHERE recipient_id=$1 AND sender_id=$2 AND NOT accepted",
            &[&actor, &other],
        ).await? > 0,
        "friend.remove" => tx.execute(
            "DELETE FROM keldryon.friendships
             WHERE (sender_id=$1 AND recipient_id=$2) OR (sender_id=$2 AND recipient_id=$1 AND accepted)",
            &[&actor, &other],
        ).await? > 0,
        _ => return Err(ApiError::missing()),
    };
    Ok(json!({"changed": changed}))
}

async fn check_group_limit(tx: &Transaction<'_>, player: i64) -> Result<(), ApiError> {
    let count: i64 = tx
        .query_one(
            "SELECT count(*) FROM keldryon.group_members WHERE account_id=$1",
            &[&player],
        )
        .await?
        .try_get(0)?;
    if count >= 16 {
        return Err(ApiError::conflict());
    }
    Ok(())
}

async fn owner(tx: &Transaction<'_>, actor: i64, group: i64) -> Result<i64, ApiError> {
    check_id(group)?;
    Ok(tx
        .query_opt(
            "SELECT g.owner_id FROM keldryon.groups g
             JOIN keldryon.group_members m ON m.group_id=g.id
             WHERE g.id=$1 AND m.account_id=$2",
            &[&group, &actor],
        )
        .await?
        .ok_or_else(ApiError::forbidden)?
        .try_get(0)?)
}

async fn manage(tx: &Transaction<'_>, actor: i64, target: Target, op: &str) -> ApiResult {
    let Target {
        group_id: group,
        player_id: other,
    } = target;
    check_id(other)?;
    if actor != owner(tx, actor, group).await? || actor == other {
        return Err(ApiError::forbidden());
    }
    if op == "group.kick" {
        let changed = tx
            .execute(
                "DELETE FROM keldryon.group_members WHERE group_id=$1 AND account_id=$2",
                &[&group, &other],
            )
            .await?
            > 0;
        if changed {
            notify(tx, actor, other, op, Some(group)).await?;
        }
        return Ok(json!({"changed":changed}));
    }
    allowed(tx, actor, other).await?;
    let is_friend: bool = tx
        .query_opt(
            "SELECT EXISTS (
                 SELECT 1 FROM keldryon.friendships WHERE accepted AND
                 ((sender_id=$1 AND recipient_id=$2) OR (sender_id=$2 AND recipient_id=$1))
             ) FROM keldryon.accounts WHERE id=$2 AND NOT disabled FOR KEY SHARE",
            &[&actor, &other],
        )
        .await?
        .ok_or_else(ApiError::forbidden)?
        .try_get(0)?;
    let row = tx
        .query_one(
            "SELECT count(*),count(*) FILTER(WHERE account_id=$2)
         FROM keldryon.group_members WHERE group_id=$1",
            &[&group, &other],
        )
        .await?;
    // Ending a friendship leaves pending invitations and memberships intact.
    if row.try_get::<_, i64>(1)? > 0 {
        return Ok(json!({"changed":false}));
    }
    if !is_friend {
        return Err(ApiError::forbidden());
    }
    if row.try_get::<_, i64>(0)? >= 16 {
        return Err(ApiError::conflict());
    }
    check_group_limit(tx, other).await?;
    tx.execute(
        "INSERT INTO keldryon.group_members(group_id,account_id) VALUES ($1,$2)",
        &[&group, &other],
    )
    .await?;
    notify(tx, actor, other, op, Some(group)).await?;
    Ok(json!({"changed":true}))
}

async fn membership(tx: &Transaction<'_>, actor: i64, group: i64, op: &str) -> ApiResult {
    let owner = owner(tx, actor, group).await?;
    let changed = match op {
        "group.accept" => {
            let updated = tx.execute(
                "UPDATE keldryon.group_members SET joined_after=
                 (SELECT coalesce(max(id),0) FROM keldryon.group_messages WHERE group_id=$1)
                 WHERE group_id=$1 AND account_id=$2 AND joined_after IS NULL",
                &[&group, &actor],
            ).await? > 0;
            if updated {
                notify(tx, actor, owner, op, Some(group)).await?;
            }
            updated
        }
        "group.decline" => tx.execute(
            "DELETE FROM keldryon.group_members WHERE group_id=$1 AND account_id=$2 AND joined_after IS NULL",
            &[&group, &actor],
        ).await? > 0,
        "group.leave" if actor != owner => tx.execute(
            "DELETE FROM keldryon.group_members WHERE group_id=$1 AND account_id=$2 AND joined_after IS NOT NULL",
            &[&group, &actor],
        ).await? > 0,
        "group.disband" if actor == owner => tx.execute(
            "DELETE FROM keldryon.groups WHERE id=$1", &[&group],
        ).await? > 0,
        _ => return Err(ApiError::forbidden()),
    };
    Ok(json!({"changed": changed}))
}

async fn joined_after(tx: &Transaction<'_>, actor: i64, group: i64) -> Result<i64, ApiError> {
    check_id(group)?;
    Ok(tx
        .query_opt(
            "SELECT joined_after FROM keldryon.group_members
         WHERE account_id=$1 AND group_id=$2 AND joined_after IS NOT NULL",
            &[&actor, &group],
        )
        .await?
        .ok_or_else(ApiError::forbidden)?
        .try_get(0)?)
}

pub(super) async fn handle(tx: &Transaction<'_>, actor: i64, op: &str, input: Value) -> ApiResult {
    if matches!(op, "friend.block" | "friend.unblock") {
        tx.batch_execute("SELECT pg_advisory_xact_lock(384271,6)")
            .await?;
    }
    // Serialize quotas, membership checks and message IDs through commit across API processes.
    tx.batch_execute("SELECT pg_advisory_xact_lock(384271,7)")
        .await?;
    match op {
        "friend.block" | "friend.unblock" | "chat.mute" | "chat.unmute" => {
            preference(tx, actor, decode::<Player>(input)?.player_id, op).await
        }
        "friend.blocks" => {
            decode::<Empty>(input)?;
            let players = items(tx.query(
                "SELECT jsonb_build_object('player_id',player_id,'blocked',blocked,'muted',muted)
                 FROM keldryon.social_blocks WHERE viewer_id=$1 ORDER BY player_id", &[&actor],
            ).await?)?;
            Ok(json!({"players":players}))
        }
        "friend.find" => {
            let Name { name } = decode(input)?;
            check_text(&name, 32)?;
            let row = tx
                .query_opt(
                    "SELECT id FROM keldryon.accounts WHERE name=$1 AND NOT disabled",
                    &[&name],
                )
                .await?
                .ok_or_else(ApiError::missing)?;
            Ok(json!({"id":row.try_get::<_,i64>(0)?, "name":name}))
        }
        "friend.list" => {
            let Empty {} = decode(input)?;
            let players = items(tx.query(
                "SELECT jsonb_build_object('id',a.id,'name',a.name,'state',
                    CASE WHEN f.accepted THEN 'friend' WHEN f.sender_id=$1 THEN 'outgoing' ELSE 'incoming' END)
                 FROM keldryon.friendships f JOIN keldryon.accounts a
                 ON a.id=CASE WHEN f.sender_id=$1 THEN f.recipient_id ELSE f.sender_id END
                 WHERE f.sender_id=$1 OR f.recipient_id=$1 ORDER BY a.id", &[&actor],
            ).await?)?;
            Ok(json!({"players":players}))
        }
        "friend.request" | "friend.accept" | "friend.decline" | "friend.remove" => {
            let Player { player_id } = decode(input)?;
            friendship(tx, actor, player_id, op).await
        }
        "group.create" => {
            let Name { name } = decode(input)?;
            check_text(&name, 64)?;
            check_group_limit(tx, actor).await?;
            let group: i64 = tx
                .query_one(
                    "INSERT INTO keldryon.groups(owner_id,name) VALUES ($1,$2) RETURNING id",
                    &[&actor, &name],
                )
                .await?
                .try_get(0)?;
            tx.execute(
                "INSERT INTO keldryon.group_members(group_id,account_id,joined_after) VALUES ($1,$2,0)",
                &[&group, &actor],
            ).await?;
            Ok(json!({"group_id":group}))
        }
        "group.list" => {
            let Empty {} = decode(input)?;
            let groups = items(
                tx.query(
                    "SELECT jsonb_build_object('group_id',g.id,'name',g.name,'owner_id',g.owner_id,
                        'invited',m.joined_after IS NULL)
                 FROM keldryon.groups g JOIN keldryon.group_members m ON m.group_id=g.id
                 WHERE m.account_id=$1 ORDER BY g.id",
                    &[&actor],
                )
                .await?,
            )?;
            Ok(json!({"groups":groups}))
        }
        "group.members" => {
            let Group { group_id } = decode(input)?;
            joined_after(tx, actor, group_id).await?;
            let members = items(tx.query(
                "SELECT jsonb_build_object('id',a.id,'name',a.name,'invited',m.joined_after IS NULL)
                 FROM keldryon.group_members m JOIN keldryon.accounts a ON a.id=m.account_id
                 JOIN keldryon.groups g ON g.id=m.group_id
                 WHERE m.group_id=$1 AND (m.joined_after IS NOT NULL OR g.owner_id=$2) ORDER BY a.id",
                &[&group_id, &actor],
            ).await?)?;
            Ok(json!({"members":members}))
        }
        "group.invite" | "group.kick" => manage(tx, actor, decode(input)?, op).await,
        "group.accept" | "group.decline" | "group.leave" | "group.disband" => {
            let Group { group_id } = decode(input)?;
            membership(tx, actor, group_id, op).await
        }
        "chat.send" => {
            let Message { group_id, text } = decode(input)?;
            check_text(&text, 1024)?;
            joined_after(tx, actor, group_id).await?;
            let id: i64 = tx.query_one(
                "INSERT INTO keldryon.group_messages(group_id,sender_id,body) VALUES ($1,$2,$3) RETURNING id",
                &[&group_id, &actor, &text],
            ).await?.try_get(0)?;
            tx.execute(
                "INSERT INTO keldryon.message_hides(message_id,viewer_id)
                 SELECT $1,m.account_id FROM keldryon.group_members m
                 JOIN keldryon.social_blocks b ON b.viewer_id=m.account_id AND b.player_id=$2
                 WHERE m.group_id=$3 AND m.joined_after IS NOT NULL",
                &[&id, &actor, &group_id],
            )
            .await?;
            tx.execute(
                "DELETE FROM keldryon.group_messages WHERE id IN
                 (SELECT id FROM keldryon.group_messages WHERE group_id=$1 ORDER BY id DESC OFFSET 50)",
                &[&group_id],
            ).await?;
            Ok(json!({"id":id}))
        }
        "chat.list" => {
            let History { group_id, after } = decode(input)?;
            visible(tx, actor, group_id, after, None).await
        }
        "chat.report" => {
            let Report {
                group_id,
                message_id,
            } = decode(input)?;
            visible(tx, actor, group_id, 0, Some(message_id)).await
        }
        "notification.list" => {
            let Empty {} = decode(input)?;
            let notifications = items(
                tx.query(
                    "SELECT jsonb_build_object('id',id,'sender_id',sender_id,'kind',kind,
                        'group_id',group_id,'unread',unread)
                 FROM keldryon.notifications WHERE recipient_id=$1 ORDER BY id DESC",
                    &[&actor],
                )
                .await?,
            )?;
            let unread = notifications.iter().filter(|n| n["unread"] == true).count();
            Ok(json!({"notifications":notifications,"unread":unread}))
        }
        "notification.ack" => {
            let Notification { id } = decode(input)?;
            check_id(id)?;
            let changed = tx.execute(
                "UPDATE keldryon.notifications SET unread=false WHERE id=$1 AND recipient_id=$2 AND unread",
                &[&id, &actor],
            ).await? > 0;
            Ok(json!({"changed": changed}))
        }
        _ => Err(ApiError::missing()),
    }
}

// Callers hold the social, lobby or party lock. Establishing a block takes all
// three, so a pending invitation cannot survive and become usable later.
pub(super) async fn allowed(tx: &Transaction<'_>, actor: i64, other: i64) -> Result<(), ApiError> {
    if tx
        .query_opt(
            "SELECT 1 FROM keldryon.social_blocks WHERE blocked AND
         ((viewer_id=$1 AND player_id=$2) OR (viewer_id=$2 AND player_id=$1)) LIMIT 1",
            &[&actor, &other],
        )
        .await?
        .is_some()
    {
        return Err(ApiError::forbidden());
    }
    Ok(())
}

async fn cancel_pending(tx: &Transaction<'_>, actor: i64, other: i64) -> Result<(), ApiError> {
    for query in [
        "DELETE FROM keldryon.friendships WHERE NOT accepted AND
         ((sender_id=$1 AND recipient_id=$2) OR (sender_id=$2 AND recipient_id=$1))",
        "DELETE FROM keldryon.group_members m USING keldryon.groups g
         WHERE g.id=m.group_id AND m.joined_after IS NULL AND
         ((g.owner_id=$1 AND m.account_id=$2) OR (g.owner_id=$2 AND m.account_id=$1))",
        "DELETE FROM keldryon.lobby_invites WHERE
         (owner_id=$1 AND account_id=$2) OR (owner_id=$2 AND account_id=$1)",
        "DELETE FROM keldryon.party_invites WHERE
         (sender_id=$1 AND recipient_id=$2) OR (sender_id=$2 AND recipient_id=$1)",
    ] {
        tx.execute(query, &[&actor, &other]).await?;
    }
    Ok(())
}

async fn preference(tx: &Transaction<'_>, actor: i64, other: i64, op: &str) -> ApiResult {
    check_id(other)?;
    if actor == other {
        return Err(ApiError::bad());
    }
    let old = tx
        .query_opt(
            "SELECT blocked,muted FROM keldryon.social_blocks WHERE viewer_id=$1 AND player_id=$2",
            &[&actor, &other],
        )
        .await?;
    let previous = match &old {
        Some(row) => (row.try_get(0)?, row.try_get(1)?),
        None => (false, false),
    };
    let (blocked, muted) = match op {
        "friend.block" => (true, previous.1),
        "friend.unblock" => (false, previous.1),
        "chat.mute" => (previous.0, true),
        "chat.unmute" => (previous.0, false),
        _ => return Err(ApiError::missing()),
    };
    if previous == (blocked, muted) {
        return Ok(json!({"changed":false}));
    }
    if !blocked && !muted {
        tx.execute(
            "DELETE FROM keldryon.social_blocks WHERE viewer_id=$1 AND player_id=$2",
            &[&actor, &other],
        )
        .await?;
    } else {
        if old.is_none() {
            let count: i64 = tx
                .query_one(
                    "SELECT count(*) FROM keldryon.social_blocks WHERE viewer_id=$1",
                    &[&actor],
                )
                .await?
                .try_get(0)?;
            if count >= 256 {
                return Err(ApiError::conflict());
            }
        }
        tx.execute(
            "INSERT INTO keldryon.social_blocks(viewer_id,player_id,blocked,muted) VALUES ($1,$2,$3,$4)
             ON CONFLICT (viewer_id,player_id) DO UPDATE SET blocked=$3,muted=$4",
            &[&actor,&other,&blocked,&muted],
        ).await?;
        if old.is_none() {
            tx.execute(
                "INSERT INTO keldryon.message_hides(message_id,viewer_id)
                 SELECT m.id,$1 FROM keldryon.group_members g
                 JOIN keldryon.group_messages m ON g.group_id=m.group_id
                 WHERE g.account_id=$1 AND m.sender_id=$2 AND m.id>g.joined_after
                 ON CONFLICT DO NOTHING",
                &[&actor, &other],
            )
            .await?;
        }
    }
    if blocked && !previous.0 {
        // The party lock follows account locks, including the preference foreign keys.
        tx.batch_execute("SELECT pg_advisory_xact_lock(384271,8)")
            .await?;
        cancel_pending(tx, actor, other).await?;
    }
    Ok(json!({"changed":true}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    group_id: i64,
    message_id: i64,
}

// Reports can only address the same retained messages this caller can read.
// Never disclose case state, reporter identity or whether someone got there first.
async fn visible(
    tx: &Transaction<'_>,
    actor: i64,
    group: i64,
    after: i64,
    report: Option<i64>,
) -> ApiResult {
    if !(0..=MAX_ID).contains(&after) {
        return Err(ApiError::bad());
    }
    if let Some(id) = report {
        check_id(id)?;
    }
    let floor = joined_after(tx, actor, group).await?.max(after);
    let messages = items(
        tx.query(
            "SELECT jsonb_build_object('id',m.id,'sender_id',m.sender_id,'text',m.body,
                'sent_at',floor(extract(epoch FROM m.sent_at))::bigint)
         FROM keldryon.group_messages m
         WHERE m.group_id=$1 AND m.id>$2
           AND ($4::bigint IS NULL OR (m.id=$4 AND m.sender_id<>$3))
           AND NOT EXISTS (SELECT 1 FROM keldryon.message_hides h
                           WHERE h.message_id=m.id AND h.viewer_id=$3)
           AND NOT EXISTS (SELECT 1 FROM keldryon.chat_reports r
                           WHERE r.message_id=m.id AND r.status='removed')
         ORDER BY m.id",
            &[&group, &floor, &actor, &report],
        )
        .await?,
    )?;
    if let Some(id) = report {
        if messages.is_empty() {
            return Err(ApiError::forbidden());
        }
        tx.execute(
            "INSERT INTO keldryon.chat_reports(message_id) VALUES ($1) ON CONFLICT DO NOTHING",
            &[&id],
        )
        .await?;
        return Ok(json!({"received":true}));
    }
    Ok(json!({"messages":messages}))
}
