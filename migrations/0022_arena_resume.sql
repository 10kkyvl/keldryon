-- A durable, bounded input journal and the two current seat generations.
-- Never store bearer credentials or standalone worker tickets here.
CREATE TABLE IF NOT EXISTS keldryon.arena_snapshots (
    match_id bigint PRIMARY KEY REFERENCES keldryon.matches ON DELETE CASCADE,
    body jsonb NOT NULL CHECK (octet_length(body::text) <= 2048),
    checksum bytea NOT NULL CHECK (octet_length(checksum) = 32)
);
INSERT INTO keldryon.schema_migrations(version) VALUES (22) ON CONFLICT DO NOTHING;
