"""Export one synthetic player's data or preview cleanup on local Compose."""

import hashlib
import json
import os
from pathlib import Path
import re
import signal
import stat
import subprocess
import sys
import tempfile

import backup
import releases
from releases import require


# Explicit projections only. In particular, shared rows never carry the other
# participant's identity or free text into the archive.
RECORDS = {
    "saves": "name,version,data,public_read FROM player_data WHERE owner_id={id} ORDER BY name",
    "receipts": "request_id,versions FROM object_receipts WHERE owner_id={id} ORDER BY request_id",
    "identities": "provider,linked_at FROM identity_links WHERE account_id={id} ORDER BY id",
    "friends": """accepted,sender_id={id} AS outgoing,count(*) AS total FROM friendships
        WHERE {id} IN (sender_id,recipient_id) GROUP BY 1,2 ORDER BY 1,2""",
    "preferences": "blocked,muted,count(*) AS total FROM social_blocks WHERE viewer_id={id} GROUP BY 1,2 ORDER BY 1,2",
    "notifications": "id,kind,unread FROM notifications WHERE recipient_id={id} ORDER BY id",
    "groups": """group_id,joined_after IS NULL AS invited,owner_id={id} AS owner
        FROM group_members JOIN groups ON groups.id=group_id WHERE account_id={id} ORDER BY group_id""",
    "messages": "id,group_id,body,sent_at FROM group_messages WHERE sender_id={id} ORDER BY id",
    "party": """party_id,confirmed,leader_id={id} AS leader FROM party_members
        JOIN parties ON parties.id=party_id WHERE account_id={id}""",
    "party_invites": "party_id,expires_at FROM party_invites WHERE recipient_id={id} ORDER BY party_id",
    "lobby": "lobby_id,heartbeat_at FROM lobby_members WHERE account_id={id}",
    "lobby_invites": "lobby_id,expires_at FROM lobby_invites WHERE account_id={id} ORDER BY lobby_id",
    "queue": "region,turn_seconds,ruleset,deadline FROM game_queue WHERE account_id={id}",
    "matches": """m.match_id,m.version,m.declined,m.winner_id={id} AS won
        FROM matches m WHERE {id} IN (m.first_id,m.second_id)
        AND NOT EXISTS (SELECT FROM team_games g WHERE g.match_id=m.match_id) ORDER BY m.match_id""",
    "team": "match_id,seat,team,ready,won FROM team_seats WHERE account_id={id} ORDER BY match_id",
    "spectating": "match_id,expires_at FROM spectator_invites WHERE account_id={id} ORDER BY match_id",
    "seasons": "month,rank,score FROM season_results WHERE account_id={id} ORDER BY month",
    "tournaments": "tournament_id FROM tournament_players WHERE account_id={id} ORDER BY tournament_id",
    "rounds": """tournament_id,slot,state,match_id,winner_id={id} AS won FROM tournament_slots
        WHERE {id} IN (first_id,second_id) ORDER BY tournament_id,slot""",
    "awards": "id,match_id,coins,points,created_at FROM wallet_ledger WHERE account_id={id} ORDER BY id",
    "balance": "coalesce(sum(coins),0) AS coins,coalesce(sum(points),0) AS points FROM wallet_ledger WHERE account_id={id}",
    "items": "achievement,item,match_id,quantity,granted_at FROM item_grants WHERE account_id={id} ORDER BY achievement",
}

REMOVE = {
    "account_secrets": "account_id={id}",
    "secret_rotations": "account_id={id}",
    "spectator_invites": "account_id={id}",
    "sessions": "account_id={id}",
    "studio_identity_proofs": "account_id={id}",
    "test_identity_proofs": """target_id={id} OR (target_id IS NULL AND subject_hash IN
        (SELECT subject_hash FROM identity_links WHERE provider='test' AND account_id={id}))""",
    "identity_links": "account_id={id}",
    "player_data": "owner_id={id}",
    "object_receipts": "owner_id={id}",
    "request_windows": "subject={id}",
    "friendships": "{id} IN (sender_id,recipient_id)",
    "social_blocks": "viewer_id={id}",
    "notifications": "recipient_id={id}",
    "message_hides": "viewer_id={id}",
    "game_queue": "account_id={id}",
    "party_invites": "{id} IN (sender_id,recipient_id)",
    "lobby_invites": "{id} IN (owner_id,account_id)",
    "group_members": "account_id={id} AND group_id NOT IN (SELECT id FROM groups WHERE owner_id={id})",
}

RETAIN = {
    "matches": "{id} IN (first_id,second_id) OR match_id IN (SELECT match_id FROM team_seats WHERE account_id={id})",
    "team_seats": "account_id={id}",
    "tournament_players": "account_id={id}",
    "tournament_slots": "{id} IN (first_id,second_id)",
    "season_results": "account_id={id}",
    "wallet_ledger": "account_id={id}",
    "item_grants": "account_id={id}",
    "other_inboxes": "sender_id={id} AND recipient_id<>{id}",
    "other_preferences": "player_id={id}",
}
REVIEW = {
    "groups": "owner_id={id}",
    "group_members": "account_id={id} AND group_id IN (SELECT id FROM groups WHERE owner_id={id})",
    "parties": "leader_id={id}",
    "party_members": "account_id={id}",
    "team_queue": "party_id IN (SELECT party_id FROM party_members WHERE account_id={id})",
    "lobby_members": "account_id={id}",
    "tournaments": "owner_id={id}",
    "group_messages": "sender_id={id}",
    "chat_reports": "message_id IN (SELECT id FROM group_messages WHERE sender_id={id})",
    "admin_events": "account_id={id}",
}


def counts(spec):
    names = {"other_inboxes": "notifications", "other_preferences": "social_blocks"}
    pairs = [
        f"'{key}',(SELECT count(*) FROM {names.get(key, key)} WHERE {where})"
        for key, where in spec.items()
    ]
    return "jsonb_build_object(" + ",".join(pairs) + ")"


def read(run, database, owner, *, output=None):
    require(type(owner) is int and 1 <= owner < 2**53, "invalid player ID")
    # Keep schema validation, ordered rows and all counts on one snapshot.
    header = """ FROM accounts WHERE id={id} AND
        (SELECT array_agg(version::bigint ORDER BY version) FROM schema_migrations)
        = ARRAY(SELECT generate_series(1,25)::bigint)"""
    if output is None:
        queries = [
            f"""SELECT jsonb_build_object(
            'account','disable and replace name, retain numeric ID',
            'remove',{counts(REMOVE)},'retain',{counts(RETAIN)},'owner_review',{counts(REVIEW)},
            'shared','preserve match history, team boards and other participants',
            'monitoring','project metrics and incident history unchanged',
            'copies','review old backups, archives and logs separately'
        )"""
            + header
        ]
    else:
        queries = [
            """SELECT jsonb_build_object('format',1,'schema',25,'account',
                jsonb_build_object('id',id,'name',name,'created_at',created_at,'disabled',disabled))"""
            + header,
            *(
                f"SELECT json_build_object('{key}', row_to_json(r)) FROM (SELECT {query}) r"
                for key, query in RECORDS.items()
            ),
            "SELECT jsonb_build_object('complete',true)",
        ]
    args = [
        "psql",
        "-XqAtw",
        "-U",
        backup.ROLE,
        "-d",
        backup.database(database),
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
    ]
    for query in queries:
        args.extend(("-c", query.format(id=owner)))
    result = run(
        *args, "-c", "COMMIT", stdout=output if output is not None else subprocess.PIPE
    )
    if output is None:
        require(result.strip(), "unknown account or incompatible schema")
        return json.loads(result)


def digest(path):
    info = path.lstat()
    require(stat.S_ISREG(info.st_mode), "expected a private regular file")
    releases.private(info, 0o600)
    with path.open("rb") as stream:
        first = json.loads(stream.readline(4096))
        require(
            first.get("format") == 1 and "account" in first,
            "unknown account or incompatible schema",
        )
        stream.seek(-min(info.st_size, 64), os.SEEK_END)
        require(stream.read().endswith(b'\n{"complete": true}\n'), "incomplete export")
        stream.seek(0)
        return hashlib.file_digest(stream, "sha256").hexdigest()


def export(run, database, owner, path):
    require(
        not path.resolve().is_relative_to(backup.ROOT), "export outside the checkout"
    )
    releases.private(path.parent.stat(), 0o700)
    with tempfile.NamedTemporaryFile(dir=path.parent) as stream:
        read(run, database, owner, output=stream)
        os.fsync(stream.fileno())
        checksum = digest(Path(stream.name))
        os.link(stream.name, path)
    return checksum


def main():
    parser = releases.Parser(
        description=__doc__, epilog="Use --test with disposable PostgreSQL 16."
    )
    commands = parser.add_subparsers(dest="action", required=True)
    for name in ("export", "preview", "verify"):
        cmd = commands.add_parser(name)
        if name != "verify":
            cmd.add_argument("owner", type=int)
        if name != "preview":
            cmd.add_argument("archive", type=Path)
        if name == "verify":
            cmd.add_argument("sha256")
    args = parser.parse_args()
    releases.user()
    if args.action == "verify":
        require(
            re.fullmatch("[a-f0-9]{64}", args.sha256)
            and digest(args.archive) == args.sha256,
            "archive verification failed",
        )
        print("Player archive OK")
        return
    backup.require_local_compose()
    database = os.environ.get("APP_DB") or backup.ROLE
    if args.action == "export":
        print(export(backup.compose, database, args.owner, args.archive))
    else:
        print(json.dumps(read(backup.compose, database, args.owner), sort_keys=True))


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    if sys.argv[1:] == ["--test"]:
        import postgres
        from test_player_data import drill

        require(__debug__, "run tests without Python optimization")
        postgres.disposable(drill)
        sys.exit(0)
    try:
        main()
    except releases.ReleaseError as error:
        sys.exit(str(error))
    except (
        KeyboardInterrupt,
        OSError,
        ValueError,
        TypeError,
        AttributeError,
        RecursionError,
        subprocess.SubprocessError,
    ):
        sys.exit(
            "Player data check failed. Check the local database, schema, file and permissions."
        )
