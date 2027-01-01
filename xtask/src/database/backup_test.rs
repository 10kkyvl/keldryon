use super::*;
use crate::offline::private;

pub(super) fn drill(root: &Path) -> Result<()> {
    let cluster = new_cluster()?;
    let clients = Clients::Local(&cluster);
    cluster.sql(
        "postgres",
        "CREATE DATABASE original OWNER keldryon TEMPLATE template0",
    )?;
    let mut migrations = fs::read_dir(root.join("migrations"))?
        .map(|p| p.map(|file| file.path()))
        .collect::<io::Result<Vec<_>>>()?;
    migrations.sort();
    for migration in migrations {
        if migration.extension().is_some_and(|x| x == "sql") {
            clients.sql("original", &fs::read_to_string(migration)?)?;
        }
    }
    clients.sql("original", FIXTURE)?;
    let archive = cluster.path().join("test backup.dump");
    dump(&cluster, &archive, "original")?;
    private(&archive.metadata()?, 0o600)?;
    clients.sql("original", "DELETE FROM keldryon.player_data")?;
    let duplicate = dump(&cluster, &archive, "original")
        .err()
        .context("backup overwrote a file")?;
    ensure!(
        duplicate.to_string() == "Archive exists. Choose a new path.",
        "unexpected duplicate error"
    );
    restore(&cluster, &archive, "recovered")?;
    let skipped = clients
        .import(&archive, "missing", |_| Ok(()))
        .err()
        .context("accepted missing import")?;
    ensure!(
        skipped.to_string() == UNVERIFIED && clients.sql("missing", EMPTY)? == "t",
        "missing import check failed"
    );
    let reused = restore(&cluster, &archive, "recovered")
        .err()
        .context("reused existing database")?;
    ensure!(reused.to_string() == CREATE_FAILED, "wrong restore error");
    for (expected, tables) in [
        (
            "0",
            &[
                "cluster_nodes",
                "secret_rotations",
                "studio_identity_proofs",
                "arena_dispatch",
                "request_windows",
                "spectator_invites",
                "staff",
                "test_identity_proofs",
                "parties",
                "party_members",
                "party_invites",
                "match_leases",
                "team_queue",
            ][..],
        ),
        (
            "1",
            &[
                "identity_links",
                "object_receipts",
                "match_rules",
                "arena_results",
                "incidents",
            ][..],
        ),
    ] {
        for table in tables {
            let query = format!("SELECT count(*) FROM keldryon.{table}");
            ensure!(
                clients.sql("original", &query)? == "1"
                    && clients.sql("recovered", &query)? == expected,
                "unexpected restore of {table}"
            );
        }
    }
    let snapshot = "SELECT a.name, version, data FROM keldryon.accounts a JOIN keldryon.player_data d ON d.owner_id = a.id";
    let journal = "SELECT * FROM keldryon.schema_migrations ORDER BY version";
    let sessions = "SELECT count(*) FROM keldryon.sessions";
    ensure!(
        clients.sql("original", snapshot)?.is_empty()
            && clients.sql("recovered", snapshot)? == r#"sample|1|{"level":7}"#
            && clients.sql("recovered", journal)? == clients.sql("original", journal)?
            && clients.sql("original", sessions)? == "2"
            && clients.sql("recovered", sessions)? == "0"
            && clients.sql("recovered", "SELECT nextval('keldryon.data_versions')")? == "2",
        "Restored state mismatch"
    );
    cluster.close()?;
    println!("Restore drill OK: profile, journal, sequence, sessions, overwrite guards");
    Ok(())
}

const FIXTURE: &str = r#"
        INSERT INTO keldryon.accounts(name) VALUES ('sample');
        INSERT INTO keldryon.player_data(owner_id, name, data)
            VALUES (1, '', '{"level":7}');
        INSERT INTO keldryon.sessions(account_id, token_hash)
            VALUES (1, repeat('a',32)::bytea);
        INSERT INTO keldryon.staff(role,token_hash) VALUES ('support',sha256('s'::bytea));
        INSERT INTO keldryon.identity_links(account_id,provider,subject_hash)
            VALUES (1,'test',sha256('i'::bytea));
        INSERT INTO keldryon.test_identity_proofs(proof_hash,subject_hash)
            VALUES (sha256('x'::bytea),sha256('y'::bytea));
        INSERT INTO keldryon.object_receipts(owner_id,request_id,request_hash,versions)
            VALUES (1,repeat('c',32),sha256('r'::bytea),ARRAY[1]);
        INSERT INTO keldryon.secret_rotations(account_id,session_id,secret_hash)
            SELECT account_id,id,sha256('u'::bytea) FROM keldryon.sessions;
        INSERT INTO keldryon.studio_identity_proofs(proof_hash,subject_hash,account_id)
            VALUES (sha256('a'::bytea),sha256('b'::bytea),1);
        INSERT INTO keldryon.cluster_nodes(name,region,slots,node,expires_at)
            VALUES ('a','east',2,repeat('b',32),statement_timestamp()+interval '3 seconds');
        INSERT INTO keldryon.accounts(name) VALUES ('second'), ('spectator');
        INSERT INTO keldryon.matches(first_id,second_id,turn_seconds,first_ready,second_ready,winner_id,remaining,deadline)
            VALUES (1,2,60,true,true,1,0,NULL);
        INSERT INTO keldryon.match_rules(match_id,ruleset) VALUES(1,'arena');
        INSERT INTO keldryon.arena_dispatch(match_id,server,key_hash) VALUES (1,'worker',sha256('worker'::bytea));
        INSERT INTO keldryon.arena_results VALUES (1,1,10,1000);
        INSERT INTO keldryon.sessions(account_id,token_hash) VALUES (3,sha256('viewer'::bytea));
        INSERT INTO keldryon.spectator_invites(match_id,account_id,session_id)
            SELECT 1,account_id,id FROM keldryon.sessions WHERE account_id=3;
        INSERT INTO keldryon.incidents(operation_id,action,role,created_at,outcome)
            VALUES (gen_random_uuid(),'admin.drain','owner',1,'attempt');
        SELECT keldryon.take_request(1,240);
        INSERT INTO keldryon.parties(leader_id,capacity) VALUES (1,2);
        INSERT INTO keldryon.party_members(party_id,account_id) VALUES (1,1);
        INSERT INTO keldryon.match_leases(match_id,epoch) VALUES(1,1);
        INSERT INTO keldryon.party_invites(party_id,sender_id,recipient_id) VALUES(1,1,2);
        INSERT INTO keldryon.team_queue(party_id,revision,region,ruleset,rule_revision,team_size)
            VALUES(1,1,'local','team',1,2);
"#;
