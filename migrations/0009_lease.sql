-- Preserve the fencing epoch across releases, including clean shutdown.
CREATE TABLE IF NOT EXISTS keldryon.match_leases (
    match_id bigint PRIMARY KEY REFERENCES keldryon.matches(match_id) ON DELETE CASCADE,
    owner text COLLATE "C" CHECK (owner ~ '^[0-9a-f]{32}$'),
    epoch bigint NOT NULL CHECK (epoch BETWEEN 1 AND 9007199254740991),
    expires_at timestamptz,
    CHECK ((owner IS NULL) = (expires_at IS NULL))
);

CREATE INDEX IF NOT EXISTS match_leases_owner
    ON keldryon.match_leases (owner) WHERE owner IS NOT NULL;

INSERT INTO keldryon.schema_migrations(version) VALUES (9) ON CONFLICT DO NOTHING;
