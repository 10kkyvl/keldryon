-- The projection used for queue/slot queries remains in matches. Only accepted
-- counter games have a replayable state. Arena owns its transient simulation.
CREATE TABLE IF NOT EXISTS keldryon.match_snapshots (
    match_id bigint PRIMARY KEY REFERENCES keldryon.matches ON DELETE CASCADE,
    body jsonb NOT NULL CHECK (octet_length(body::text) <= 512),
    checksum bytea NOT NULL CHECK (octet_length(checksum) = 32)
);

CREATE TABLE IF NOT EXISTS keldryon.match_commands (
    match_id bigint NOT NULL REFERENCES keldryon.match_snapshots ON DELETE CASCADE,
    version integer NOT NULL CHECK (version BETWEEN 1 AND 12 AND version % 4 <> 0),
    body jsonb NOT NULL CHECK (octet_length(body::text) <= 256),
    checksum bytea NOT NULL CHECK (octet_length(checksum) = 32),
    PRIMARY KEY (match_id, version)
);
-- At most three rows even if a writer forgets to prune the previous interval.
CREATE UNIQUE INDEX IF NOT EXISTS match_command_slot
    ON keldryon.match_commands(match_id, (version % 4));

CREATE OR REPLACE VIEW keldryon.counter_frame AS
SELECT match_id, jsonb_build_object(
    'format', 1, 'match_id', match_id, 'first_id', first_id, 'second_id', second_id,
    'turn_seconds', turn_seconds, 'ruleset', ruleset, 'revision', revision,
    'version', version, 'remaining', remaining, 'last_take', last_take,
    'deadline_ms', (extract(epoch FROM deadline) * 1000)::bigint, 'winner_id', winner_id
) AS body
FROM keldryon.matches JOIN keldryon.match_rules USING (match_id)
WHERE first_ready AND second_ready AND ruleset IN ('sparks', 'stride');

-- The old schema had no input history. Trust the last committed state once.
-- A later migration replay must never repair a missing or corrupt checkpoint.
DO $$
BEGIN
    IF NOT EXISTS (SELECT FROM keldryon.schema_migrations WHERE version = 19) THEN
        INSERT INTO keldryon.match_snapshots
        SELECT match_id, body, sha256(convert_to(body::text, 'UTF8'))
        FROM keldryon.counter_frame;
    END IF;
END $$;

INSERT INTO keldryon.schema_migrations(version) VALUES (19) ON CONFLICT DO NOTHING;
