CREATE TABLE IF NOT EXISTS keldryon.game_queue (
    queue_id bigint GENERATED ALWAYS AS IDENTITY (MAXVALUE 9007199254740991) PRIMARY KEY,
    account_id bigint NOT NULL UNIQUE REFERENCES keldryon.accounts(id) ON DELETE CASCADE,
    region text COLLATE "C" NOT NULL CHECK (region ~ '^[a-z][a-z0-9-]{0,15}$'),
    turn_seconds integer NOT NULL CHECK (turn_seconds IN (60, 300)),
    wins bigint NOT NULL CHECK (wins BETWEEN 0 AND 9007199254740991),
    max_win_gap bigint NOT NULL CHECK (max_win_gap BETWEEN 0 AND 9007199254740991),
    deadline timestamptz NOT NULL DEFAULT
        date_trunc('milliseconds', statement_timestamp()) + interval '5 minutes'
);

CREATE TABLE IF NOT EXISTS keldryon.matches (
    match_id bigint GENERATED ALWAYS AS IDENTITY (MAXVALUE 9007199254740991) PRIMARY KEY,
    first_id bigint NOT NULL REFERENCES keldryon.accounts(id),
    second_id bigint NOT NULL REFERENCES keldryon.accounts(id),
    turn_seconds integer NOT NULL CHECK (turn_seconds IN (60, 300)),
    first_ready boolean NOT NULL DEFAULT false,
    second_ready boolean NOT NULL DEFAULT false,
    declined boolean NOT NULL DEFAULT false,
    deadline timestamptz DEFAULT
        date_trunc('milliseconds', statement_timestamp()) + interval '30 seconds',
    version integer NOT NULL DEFAULT 0 CHECK (version BETWEEN 0 AND 12),
    remaining integer NOT NULL DEFAULT 12 CHECK (remaining BETWEEN 0 AND 12),
    last_take integer NOT NULL DEFAULT 0 CHECK (last_take BETWEEN 0 AND 3),
    winner_id bigint,
    CHECK (first_id <> second_id),
    CHECK (winner_id IN (first_id, second_id)),
    CHECK ((winner_id IS NOT NULL) = (remaining = 0)),
    CHECK ((deadline IS NULL) = (declined OR winner_id IS NOT NULL)),
    CHECK (NOT declined OR NOT (first_ready AND second_ready)),
    CHECK (version = 0 OR (first_ready AND second_ready)),
    CHECK ((version = 0) = (last_take = 0))
);

CREATE INDEX IF NOT EXISTS matches_first_deadline
    ON keldryon.matches (first_id, deadline) WHERE deadline IS NOT NULL;
CREATE INDEX IF NOT EXISTS matches_second_deadline
    ON keldryon.matches (second_id, deadline) WHERE deadline IS NOT NULL;

-- Both reads and guarded writes apply the same deadline, even after a restart.
CREATE OR REPLACE VIEW keldryon.match_state AS
SELECT m.*,
       CASE WHEN declined THEN 'declined'
            WHEN winner_id IS NOT NULL THEN 'finished'
            WHEN deadline <= statement_timestamp() THEN 'expired'
            WHEN first_ready AND second_ready THEN 'playing'
            ELSE 'ready' END AS state,
       CASE WHEN version % 2 = 0 THEN first_id ELSE second_id END AS next_id
FROM keldryon.matches m;

INSERT INTO keldryon.schema_migrations(version) VALUES (5) ON CONFLICT DO NOTHING;
