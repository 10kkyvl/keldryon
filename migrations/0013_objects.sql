-- Keep compact receipts independent of the current contents of a player's objects.
CREATE TABLE IF NOT EXISTS keldryon.object_receipts (
    owner_id bigint NOT NULL REFERENCES keldryon.accounts(id) ON DELETE CASCADE,
    request_id text COLLATE "C" NOT NULL CHECK (request_id ~ '^[a-f0-9]{32}$'),
    request_hash bytea NOT NULL CHECK (octet_length(request_hash) = 32),
    versions bigint[] NOT NULL CHECK (cardinality(versions) BETWEEN 0 AND 8),
    PRIMARY KEY (owner_id, request_id)
);

INSERT INTO keldryon.schema_migrations(version) VALUES (13) ON CONFLICT DO NOTHING;
