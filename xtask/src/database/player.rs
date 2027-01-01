//! Export one player's private snapshot. The preview never writes any rows.
use super::*;
use crate::offline;
use serde_json::Value;
use std::io::{BufRead, BufReader, Read, SeekFrom, Write};

#[path = "player_test.rs"]
mod drill;

const USAGE: &str = "Usage: cargo xtask player-data export ID ARCHIVE | preview ID | verify ARCHIVE SHA256 | --test";
const FAILED: &str =
    "Player data check failed. Check the local database, schema, file and permissions.";
const MISSING: &str = "unknown account or incompatible schema";
const HEADER: &str = " FROM accounts WHERE id={id} AND
        (SELECT array_agg(version::bigint ORDER BY version) FROM schema_migrations)
        = ARRAY(SELECT generate_series(1,25)::bigint)";

// Explicit projections prevent a shared row from exporting another player's
// identity, credentials or free text. Review these with every schema change.
const RECORDS:&[(&str,&str)]=&[
    ("saves","name,version,data,public_read FROM player_data WHERE owner_id={id} ORDER BY name"),
    ("receipts","request_id,versions FROM object_receipts WHERE owner_id={id} ORDER BY request_id"),
    ("identities","provider,linked_at FROM identity_links WHERE account_id={id} ORDER BY id"),
    ("friends","accepted,sender_id={id} AS outgoing,count(*) AS total FROM friendships
        WHERE {id} IN (sender_id,recipient_id) GROUP BY 1,2 ORDER BY 1,2"),
    ("preferences","blocked,muted,count(*) AS total FROM social_blocks WHERE viewer_id={id} GROUP BY 1,2 ORDER BY 1,2"),
    ("notifications","id,kind,unread FROM notifications WHERE recipient_id={id} ORDER BY id"),
    ("groups","group_id,joined_after IS NULL AS invited,owner_id={id} AS owner
        FROM group_members JOIN groups ON groups.id=group_id WHERE account_id={id} ORDER BY group_id"),
    ("messages","id,group_id,body,sent_at FROM group_messages WHERE sender_id={id} ORDER BY id"),
    ("party","party_id,confirmed,leader_id={id} AS leader FROM party_members
        JOIN parties ON parties.id=party_id WHERE account_id={id}"),
    ("party_invites","party_id,expires_at FROM party_invites WHERE recipient_id={id} ORDER BY party_id"),
    ("lobby","lobby_id,heartbeat_at FROM lobby_members WHERE account_id={id}"),
    ("lobby_invites","lobby_id,expires_at FROM lobby_invites WHERE account_id={id} ORDER BY lobby_id"),
    ("queue","region,turn_seconds,ruleset,deadline FROM game_queue WHERE account_id={id}"),
    ("matches","m.match_id,m.version,m.declined,m.winner_id={id} AS won
        FROM matches m WHERE {id} IN (m.first_id,m.second_id)
        AND NOT EXISTS (SELECT FROM team_games g WHERE g.match_id=m.match_id) ORDER BY m.match_id"),
    ("team","match_id,seat,team,ready,won FROM team_seats WHERE account_id={id} ORDER BY match_id"),
    ("spectating","match_id,expires_at FROM spectator_invites WHERE account_id={id} ORDER BY match_id"),
    ("seasons","month,rank,score FROM season_results WHERE account_id={id} ORDER BY month"),
    ("tournaments","tournament_id FROM tournament_players WHERE account_id={id} ORDER BY tournament_id"),
    ("rounds","tournament_id,slot,state,match_id,winner_id={id} AS won FROM tournament_slots
        WHERE {id} IN (first_id,second_id) ORDER BY tournament_id,slot"),
    ("awards","id,match_id,coins,points,created_at FROM wallet_ledger WHERE account_id={id} ORDER BY id"),
    ("balance","coalesce(sum(coins),0) AS coins,coalesce(sum(points),0) AS points FROM wallet_ledger WHERE account_id={id}"),
    ("items","achievement,item,match_id,quantity,granted_at FROM item_grants WHERE account_id={id} ORDER BY achievement"),
];

const REMOVE: &[(&str, &str)] = &[
    ("account_secrets", "account_id={id}"),
    ("secret_rotations", "account_id={id}"),
    ("spectator_invites", "account_id={id}"),
    ("sessions", "account_id={id}"),
    ("studio_identity_proofs", "account_id={id}"),
    (
        "test_identity_proofs",
        "target_id={id} OR (target_id IS NULL AND subject_hash IN
        (SELECT subject_hash FROM identity_links WHERE provider='test' AND account_id={id}))",
    ),
    ("identity_links", "account_id={id}"),
    ("player_data", "owner_id={id}"),
    ("object_receipts", "owner_id={id}"),
    ("request_windows", "subject={id}"),
    ("friendships", "{id} IN (sender_id,recipient_id)"),
    ("social_blocks", "viewer_id={id}"),
    ("notifications", "recipient_id={id}"),
    ("message_hides", "viewer_id={id}"),
    ("game_queue", "account_id={id}"),
    ("party_invites", "{id} IN (sender_id,recipient_id)"),
    ("lobby_invites", "{id} IN (owner_id,account_id)"),
    (
        "group_members",
        "account_id={id} AND group_id NOT IN (SELECT id FROM groups WHERE owner_id={id})",
    ),
];

const RETAIN: &[(&str, &str)] = &[
    (
        "matches",
        "{id} IN (first_id,second_id) OR match_id IN (SELECT match_id FROM team_seats WHERE account_id={id})",
    ),
    ("team_seats", "account_id={id}"),
    ("tournament_players", "account_id={id}"),
    ("tournament_slots", "{id} IN (first_id,second_id)"),
    ("season_results", "account_id={id}"),
    ("wallet_ledger", "account_id={id}"),
    ("item_grants", "account_id={id}"),
    ("other_inboxes", "sender_id={id} AND recipient_id<>{id}"),
    ("other_preferences", "player_id={id}"),
];

const REVIEW: &[(&str, &str)] = &[
    ("groups", "owner_id={id}"),
    (
        "group_members",
        "account_id={id} AND group_id IN (SELECT id FROM groups WHERE owner_id={id})",
    ),
    ("parties", "leader_id={id}"),
    ("party_members", "account_id={id}"),
    (
        "team_queue",
        "party_id IN (SELECT party_id FROM party_members WHERE account_id={id})",
    ),
    ("lobby_members", "account_id={id}"),
    ("tournaments", "owner_id={id}"),
    ("group_messages", "sender_id={id}"),
    (
        "chat_reports",
        "message_id IN (SELECT id FROM group_messages WHERE sender_id={id})",
    ),
    ("admin_events", "account_id={id}"),
];

fn counts(tables: &[(&str, &str)]) -> String {
    let pairs = tables
        .iter()
        .map(|&(key, predicate)| {
            let name = match key {
                "other_inboxes" => "notifications",
                "other_preferences" => "social_blocks",
                _ => key,
            };
            format!("'{key}',(SELECT count(*) FROM {name} WHERE {predicate})")
        })
        .collect::<Vec<_>>();
    format!("jsonb_build_object({})", pairs.join(","))
}

// A single snapshot covers the full journal check, owner, rows and counts.
fn begin(clients: Clients<'_>, name: &str, id: u64) -> Result<Command> {
    ensure!((1..(1_u64 << 53)).contains(&id), "invalid player ID");
    let mut cmd = clients.cmd("psql");
    cmd.stdin(Stdio::null()).args([
        "-XqAtw",
        "-U",
        ROLE,
        "-d",
        database(name)?,
        "-v",
        "ON_ERROR_STOP=1",
        "-v",
        "FETCH_COUNT=256",
        "-c",
        "BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY",
        "-c",
        "SET LOCAL search_path=pg_catalog,keldryon",
        "-c",
        "SET LOCAL TIME ZONE 'UTC'",
        "-c",
        "SET LOCAL DateStyle='ISO, YMD'",
        "-c",
        "SET LOCAL statement_timeout='15s'",
    ]);
    Ok(cmd)
}

fn preview(clients: Clients<'_>, name: &str, id: u64) -> Result<Value> {
    let mut cmd = begin(clients, name, id)?;
    let sql = format!(
        "SELECT jsonb_build_object(
            'account','disable and replace name, retain numeric ID',
            'remove',{},'retain',{},'owner_review',{},
            'shared','preserve match history, team boards and other participants',
            'monitoring','project metrics and incident history unchanged',
            'copies','review old backups, archives and logs separately'
        ){HEADER}",
        counts(REMOVE),
        counts(RETAIN),
        counts(REVIEW)
    )
    .replace("{id}", &id.to_string());
    let data = clients.run(cmd.args(["-c", &sql, "-c", "COMMIT"]), FAILED)?;
    ensure!(!data.trim_ascii().is_empty(), MISSING);
    let mut result: Value = serde_json::from_slice(&data)?;
    result.sort_all_objects();
    Ok(result)
}

fn digest(path: &Path) -> Result<String> {
    let mut file = private_input(path)?;
    let mut first = Vec::new();
    BufReader::new((&mut file).take(4096)).read_until(b'\n', &mut first)?;
    let header: Value = serde_json::from_slice(&first).context(MISSING)?;
    ensure!(
        header["format"] == 1 && header.get("account").is_some(),
        MISSING
    );
    const END: &[u8] = b"\n{\"complete\": true}\n";
    let mut end = [0_u8; END.len()];
    file.seek(SeekFrom::End(-(END.len() as i64)))?;
    file.read_exact(&mut end)?;
    ensure!(end == END, "incomplete export");
    file.rewind()?;
    sha256(file)
}

fn export(root: &Path, clients: Clients<'_>, name: &str, id: u64, path: &Path) -> Result<String> {
    let path = external(root, path)?;
    let parent = path.parent().context("export outside the checkout")?;
    offline::private(&parent.metadata()?, 0o700)?;
    let temp = NamedTempFile::new_in(parent)?;
    let mut cmd = begin(clients, name, id)?;
    let owner = id.to_string();
    let account="SELECT jsonb_build_object('format',1,'schema',25,'account',
                jsonb_build_object('id',id,'name',name,'created_at',created_at,'disabled',disabled))";
    cmd.arg("-c")
        .arg(format!("{account}{HEADER}").replace("{id}", &owner));
    for (key, query) in RECORDS {
        let query = query.replace("{id}", &owner);
        cmd.arg("-c").arg(format!(
            "SELECT json_build_object('{key}', row_to_json(r)) FROM (SELECT {query}) r"
        ));
    }
    cmd.args([
        "-c",
        "SELECT jsonb_build_object('complete',true)",
        "-c",
        "COMMIT",
    ]);
    clients.stream(cmd.stdout(temp.as_file().try_clone()?), FAILED)?;
    temp.as_file().sync_all()?;
    let checksum = digest(temp.path())?;
    fs::hard_link(temp.path(), path)?;
    Ok(checksum)
}

fn execute(root: &Path, words: &[&str]) -> Result<()> {
    offline::user()?;
    let mut out = io::stdout().lock();
    match words {
        ["verify", path, expected] => {
            ensure!(
                expected.len() == 64
                    && expected
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                    && digest(Path::new(path))? == *expected,
                "archive verification failed"
            );
            writeln!(out, "Player archive OK")?;
        }
        ["export", id, path] => {
            let owner = id.parse().context("invalid player ID")?;
            let result = export(
                root,
                Clients::compose(root)?,
                &app_db()?,
                owner,
                Path::new(path),
            )?;
            writeln!(out, "{result}")?;
        }
        ["preview", id] => {
            let owner = id.parse().context("invalid player ID")?;
            let plan = preview(Clients::compose(root)?, &app_db()?, owner)?;
            writeln!(out, "{plan}")?;
        }
        _ => bail!(USAGE),
    }
    Ok(())
}

pub fn player_data(root: &Path, args: &[String]) -> Result<()> {
    let words: Vec<_> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["--test"] => drill::test(root),
        ["--help" | "-h"] => {
            println!("{USAGE}");
            Ok(())
        }
        _ => execute(root, &words).map_err(|e| {
            if e.is::<io::Error>() || e.is::<serde_json::Error>() {
                anyhow!(FAILED)
            } else {
                e
            }
        }),
    }
}
