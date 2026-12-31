-- Only the first upgrade may supply a missing legacy Sparks pin. Startup
-- must reject missing pins once this migration has been recorded.
ALTER TABLE keldryon.match_rules ADD COLUMN IF NOT EXISTS revision integer;
DO $$
BEGIN
    IF NOT EXISTS (SELECT FROM keldryon.schema_migrations WHERE version=18) THEN
        INSERT INTO keldryon.match_rules (match_id,ruleset,revision)
        SELECT match_id,'sparks',1 FROM keldryon.matches ON CONFLICT DO NOTHING;
        UPDATE keldryon.match_rules SET revision=1 WHERE revision IS NULL;
    END IF;
END $$;
ALTER TABLE keldryon.match_rules ALTER COLUMN revision SET NOT NULL;
CREATE TABLE IF NOT EXISTS keldryon.rule_defaults (
    ruleset text PRIMARY KEY, revision integer NOT NULL
);
INSERT INTO keldryon.rule_defaults VALUES ('sparks',1),('stride',1),('arena',1)
    ON CONFLICT DO NOTHING;

CREATE OR REPLACE FUNCTION keldryon.pin_revision() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    SELECT revision INTO STRICT NEW.revision FROM keldryon.rule_defaults
    WHERE ruleset=NEW.ruleset;
    RETURN NEW;
END $$;
CREATE OR REPLACE TRIGGER set_revision BEFORE INSERT ON keldryon.match_rules
    FOR EACH ROW EXECUTE FUNCTION keldryon.pin_revision();

-- An interrupted worker or restore must never allow a second assignment.
ALTER TABLE keldryon.match_rules ADD COLUMN IF NOT EXISTS dispatched boolean NOT NULL DEFAULT false;

-- Reads stop at the deadline independently of the batch cleanup clock.
CREATE UNLOGGED TABLE IF NOT EXISTS keldryon.arena_dispatch (
    match_id bigint PRIMARY KEY REFERENCES keldryon.matches ON DELETE CASCADE,
    server text NOT NULL,
    issued_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    key_hash bytea NOT NULL CHECK (octet_length(key_hash)=32),
    first_ticket text, second_ticket text,
    started_at timestamptz
);
CREATE INDEX IF NOT EXISTS arena_window ON keldryon.arena_dispatch(issued_at)
    WHERE first_ticket IS NOT NULL;
CREATE INDEX IF NOT EXISTS arena_retention ON keldryon.arena_dispatch(issued_at);
CREATE TABLE IF NOT EXISTS keldryon.arena_results (
    match_id bigint PRIMARY KEY REFERENCES keldryon.matches ON DELETE CASCADE,
    winner_id bigint NOT NULL REFERENCES keldryon.accounts,
    ticks integer NOT NULL CHECK (ticks BETWEEN 1 AND 240),
    simulation_ns bigint NOT NULL CHECK (simulation_ns BETWEEN 0 AND 12000000000)
);
INSERT INTO keldryon.schema_migrations(version) VALUES (18) ON CONFLICT DO NOTHING;
