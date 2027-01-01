-- An assignment is unique by match. Only new, explicitly replayable launches
-- can recover their tickets, and only before a worker acknowledges the start.
ALTER TABLE keldryon.arena_dispatch
    ADD COLUMN IF NOT EXISTS replayable boolean NOT NULL DEFAULT false,
    ADD COLUMN IF NOT EXISTS cancelled_at timestamptz;
CREATE UNIQUE INDEX IF NOT EXISTS arena_launch_key ON keldryon.arena_dispatch(key_hash);
INSERT INTO keldryon.schema_migrations(version) VALUES (21) ON CONFLICT DO NOTHING;
