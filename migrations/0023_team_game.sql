-- Pending tickets follow the temporary party. A match keeps its own roster.
CREATE TABLE IF NOT EXISTS keldryon.team_queue (
    queue_id bigint GENERATED ALWAYS AS IDENTITY (MAXVALUE 9007199254740991) PRIMARY KEY,
    party_id bigint NOT NULL UNIQUE REFERENCES keldryon.parties(id) ON DELETE CASCADE,
    revision bigint NOT NULL,
    region text COLLATE "C" NOT NULL CHECK (region ~ '^[a-z][a-z0-9-]{0,15}$'),
    ruleset text NOT NULL,
    rule_revision integer NOT NULL,
    team_size integer NOT NULL CHECK (team_size BETWEEN 2 AND 4),
    latency_ms integer CHECK (latency_ms BETWEEN 1 AND 150),
    points bigint CHECK (points >= 0),
    CHECK ((latency_ms IS NULL) = (points IS NULL)),
    queued_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    deadline timestamptz NOT NULL DEFAULT
        date_trunc('milliseconds', statement_timestamp()) + interval '5 minutes'
);

-- matches still owns the common clock, placement, lease and one budget slot.
-- Its two representatives track the sides. Only team_seats determines rewards.
CREATE TABLE IF NOT EXISTS keldryon.team_games (
    match_id bigint PRIMARY KEY REFERENCES keldryon.matches ON DELETE CASCADE,
    ruleset text NOT NULL,
    revision integer NOT NULL,
    team_size integer NOT NULL CHECK (team_size BETWEEN 2 AND 4),
    region text COLLATE "C" NOT NULL CHECK (region ~ '^[a-z][a-z0-9-]{0,15}$'),
    measured boolean NOT NULL,
    board jsonb NOT NULL DEFAULT '{}' CHECK (octet_length(board::text) <= 16384),
    version integer NOT NULL DEFAULT 0 CHECK (version >= 0),
    winner_team integer CHECK (winner_team IN (1,2))
);
CREATE TABLE IF NOT EXISTS keldryon.team_seats (
    match_id bigint NOT NULL REFERENCES keldryon.team_games ON DELETE CASCADE,
    party_id bigint NOT NULL,
    seat integer NOT NULL CHECK (seat BETWEEN 0 AND 7),
    account_id bigint NOT NULL REFERENCES keldryon.accounts(id),
    team integer NOT NULL CHECK (team IN (1,2)),
    ready boolean NOT NULL DEFAULT false,
    won boolean,
    PRIMARY KEY (match_id,seat),
    UNIQUE (account_id,match_id)
);

CREATE INDEX IF NOT EXISTS team_seats_party ON keldryon.team_seats(party_id,match_id);

-- Keep the one-recipient constraint for legacy awards, including concurrent
-- direct calls to award_match. A team win requires a recorded winning seat.
DO $$
BEGIN
    IF NOT EXISTS (SELECT FROM keldryon.schema_migrations WHERE version=23) THEN
        ALTER TABLE keldryon.wallet_ledger
            ADD COLUMN team_win boolean NOT NULL DEFAULT false,
            DROP CONSTRAINT wallet_ledger_pkey,
            ADD PRIMARY KEY (match_id, account_id);
        CREATE UNIQUE INDEX single_winner ON keldryon.wallet_ledger(match_id)
            WHERE NOT team_win;
        ALTER TABLE keldryon.item_grants
            DROP CONSTRAINT item_grants_match_id_achievement_key,
            ADD FOREIGN KEY (match_id,account_id)
                REFERENCES keldryon.wallet_ledger(match_id,account_id);
    END IF;
END $$;

CREATE OR REPLACE FUNCTION keldryon.award_match(winner bigint, game_id bigint)
RETURNS boolean LANGUAGE plpgsql AS $$
DECLARE
    is_team boolean := EXISTS (SELECT FROM keldryon.team_games WHERE match_id=game_id);
BEGIN
    IF is_team AND NOT EXISTS (
        SELECT FROM keldryon.team_seats WHERE match_id=game_id AND account_id=winner AND won
    ) THEN
        RETURN false;
    END IF;
    INSERT INTO keldryon.wallet_ledger (match_id, account_id, team_win)
    VALUES (game_id, winner, is_team) ON CONFLICT DO NOTHING;
    IF FOUND THEN
        RETURN true;
    END IF;
    RETURN EXISTS (
        SELECT FROM keldryon.wallet_ledger
        WHERE match_id=game_id AND account_id=winner AND team_win=is_team
    );
END;
$$;
INSERT INTO keldryon.schema_migrations(version) VALUES (23) ON CONFLICT DO NOTHING;
