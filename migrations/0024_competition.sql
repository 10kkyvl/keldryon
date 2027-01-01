-- One finish instant for every winner, even if individual ledger inserts straddle midnight.
CREATE TABLE IF NOT EXISTS keldryon.match_finishes (
    match_id bigint PRIMARY KEY REFERENCES keldryon.matches ON DELETE CASCADE,
    finished_at timestamptz NOT NULL
);
CREATE INDEX IF NOT EXISTS finishes_by_time ON keldryon.match_finishes(finished_at);

CREATE TABLE IF NOT EXISTS keldryon.closed_seasons (
    month date PRIMARY KEY CHECK (extract(day FROM month)=1)
);
CREATE TABLE IF NOT EXISTS keldryon.season_results (
    month date REFERENCES keldryon.closed_seasons,
    rank bigint CHECK (rank > 0),
    account_id bigint NOT NULL REFERENCES keldryon.accounts,
    score bigint NOT NULL CHECK (score > 0),
    PRIMARY KEY (month, rank),
    UNIQUE (month, account_id)
);

-- Previous versions only recorded award times. Derive a single historical
-- instant from the first award, once, without changing any wallet entries.
DO $$
BEGIN
    IF NOT EXISTS (SELECT FROM keldryon.schema_migrations WHERE version=24) THEN
        INSERT INTO keldryon.match_finishes
        SELECT match_id,min(w.created_at) FROM keldryon.wallet_ledger w
        JOIN keldryon.matches m USING(match_id)
        WHERE m.winner_id IS NOT NULL GROUP BY match_id;
    END IF;
END $$;

CREATE OR REPLACE FUNCTION keldryon.record_finish() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    -- Game writers and closure share the game lock. Fail closed on clock rollback.
    IF EXISTS (SELECT FROM keldryon.closed_seasons
        WHERE month=date_trunc('month',statement_timestamp() AT TIME ZONE 'UTC')::date) THEN
        RAISE EXCEPTION 'Season closed' USING ERRCODE='40001';
    END IF;
    INSERT INTO keldryon.match_finishes VALUES (NEW.match_id, statement_timestamp());
    RETURN NEW;
END $$;
CREATE OR REPLACE TRIGGER record_finish AFTER UPDATE ON keldryon.matches
    FOR EACH ROW WHEN (OLD.winner_id IS NULL AND NEW.winner_id IS NOT NULL)
    EXECUTE FUNCTION keldryon.record_finish();

CREATE OR REPLACE FUNCTION keldryon.season_board(first_day date)
RETURNS TABLE (rank bigint, account_id bigint, score bigint) LANGUAGE sql STABLE AS $$
    SELECT row_number() OVER (ORDER BY sum(w.points) DESC, w.account_id),
           w.account_id, sum(w.points)
    FROM keldryon.match_finishes f
    JOIN keldryon.wallet_ledger w USING(match_id)
    JOIN keldryon.accounts a ON a.id=w.account_id
    WHERE NOT a.disabled AND f.finished_at >= first_day::timestamp AT TIME ZONE 'UTC'
      AND f.finished_at < (first_day + interval '1 month') AT TIME ZONE 'UTC'
    GROUP BY w.account_id
$$;

CREATE TABLE IF NOT EXISTS keldryon.tournaments (
    tournament_id bigint GENERATED ALWAYS AS IDENTITY (MAXVALUE 9007199254740991) PRIMARY KEY,
    owner_id bigint NOT NULL REFERENCES keldryon.accounts,
    region text COLLATE "C" NOT NULL CHECK (region ~ '^[a-z][a-z0-9-]{0,15}$'),
    started boolean NOT NULL DEFAULT false
);
CREATE UNIQUE INDEX IF NOT EXISTS one_registration ON keldryon.tournaments(owner_id)
    WHERE NOT started;
CREATE TABLE IF NOT EXISTS keldryon.tournament_players (
    tournament_id bigint REFERENCES keldryon.tournaments,
    account_id bigint REFERENCES keldryon.accounts,
    PRIMARY KEY (tournament_id,account_id)
);

-- Slots use a binary tree. The two children of slot n are 2n and 2n+1.
CREATE TABLE IF NOT EXISTS keldryon.tournament_slots (
    tournament_id bigint REFERENCES keldryon.tournaments,
    slot integer CHECK (slot BETWEEN 1 AND 7),
    first_id bigint,
    second_id bigint,
    match_id bigint UNIQUE REFERENCES keldryon.matches,
    state text NOT NULL CHECK (state IN ('pending','paired','won','walkover','bye','absent')),
    deadline timestamptz,
    winner_id bigint,
    PRIMARY KEY (tournament_id,slot),
    FOREIGN KEY (tournament_id,first_id) REFERENCES keldryon.tournament_players,
    FOREIGN KEY (tournament_id,second_id) REFERENCES keldryon.tournament_players,
    CHECK (first_id <> second_id),
    CHECK ((state='pending')=(deadline IS NOT NULL)),
    CHECK (state NOT IN ('paired','won','walkover') OR match_id IS NOT NULL),
    CHECK ((state IN ('won','walkover','bye'))=(winner_id IS NOT NULL)),
    CHECK (winner_id IS NULL OR winner_id=coalesce(first_id,second_id)
            OR winner_id=coalesce(second_id,first_id))
);

-- An invitation is never an extra match seat or a bearer credential.
-- The first successful read binds it to a single live player session.
CREATE UNLOGGED TABLE IF NOT EXISTS keldryon.spectator_invites (
    match_id bigint REFERENCES keldryon.matches ON DELETE CASCADE,
    account_id bigint REFERENCES keldryon.accounts ON DELETE CASCADE,
    session_id bigint REFERENCES keldryon.sessions ON DELETE CASCADE,
    expires_at timestamptz NOT NULL DEFAULT
        date_trunc('milliseconds',statement_timestamp()) + interval '5 minutes',
    PRIMARY KEY (match_id,account_id)
);
CREATE INDEX IF NOT EXISTS spectator_expiry ON keldryon.spectator_invites(expires_at);
CREATE INDEX IF NOT EXISTS spectator_session ON keldryon.spectator_invites(session_id);

INSERT INTO keldryon.schema_migrations(version) VALUES (24) ON CONFLICT DO NOTHING;
