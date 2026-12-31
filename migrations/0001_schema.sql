CREATE SCHEMA IF NOT EXISTS keldryon;

CREATE TABLE IF NOT EXISTS keldryon.schema_migrations (
    version integer PRIMARY KEY CHECK (version > 0),
    applied_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP
);

INSERT INTO keldryon.schema_migrations (version) VALUES (1)
ON CONFLICT (version) DO NOTHING;
