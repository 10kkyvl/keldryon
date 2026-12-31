-- Recreating a deleted key must never revive an old version.
CREATE SEQUENCE IF NOT EXISTS keldryon.data_versions AS bigint
    MAXVALUE 9007199254740991 NO CYCLE;

CREATE TABLE IF NOT EXISTS keldryon.player_data (
    owner_id bigint NOT NULL REFERENCES keldryon.accounts(id) ON DELETE CASCADE,
    name text COLLATE "C" NOT NULL,
    version bigint NOT NULL DEFAULT nextval('keldryon.data_versions')
        CHECK (version BETWEEN 1 AND 9007199254740991),
    data json NOT NULL CHECK (octet_length(data::text) <= 4096),
    public_read boolean NOT NULL DEFAULT false,
    PRIMARY KEY (owner_id, name),
    -- Only the server can select the empty name, reserved for the private profile.
    CHECK ((name = '' AND NOT public_read AND json_typeof(data) = 'object')
        OR name ~ '^[A-Za-z0-9_.-]{1,64}$')
);

INSERT INTO keldryon.schema_migrations (version) VALUES (3) ON CONFLICT DO NOTHING;
