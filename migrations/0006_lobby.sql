CREATE TABLE IF NOT EXISTS keldryon.lobbies (
    lobby_id bigint GENERATED ALWAYS AS IDENTITY (MAXVALUE 9007199254740991) PRIMARY KEY,
    capacity integer NOT NULL CHECK (capacity BETWEEN 2 AND 8)
);

-- The earliest remaining seat owns the lobby, including during reconnect grace.
CREATE TABLE IF NOT EXISTS keldryon.lobby_members (
    account_id bigint PRIMARY KEY REFERENCES keldryon.accounts(id) ON DELETE CASCADE,
    lobby_id bigint NOT NULL REFERENCES keldryon.lobbies(lobby_id) ON DELETE CASCADE,
    seat bigint GENERATED ALWAYS AS IDENTITY UNIQUE,
    heartbeat_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    UNIQUE (lobby_id, account_id)
);

CREATE TABLE IF NOT EXISTS keldryon.lobby_invites (
    lobby_id bigint NOT NULL,
    owner_id bigint NOT NULL,
    account_id bigint NOT NULL REFERENCES keldryon.accounts(id) ON DELETE CASCADE,
    expires_at timestamptz NOT NULL DEFAULT statement_timestamp() + interval '5 minutes',
    PRIMARY KEY (lobby_id, account_id),
    CHECK (account_id <> owner_id),
    FOREIGN KEY (lobby_id, owner_id)
        REFERENCES keldryon.lobby_members(lobby_id, account_id) ON DELETE CASCADE
);

INSERT INTO keldryon.schema_migrations(version) VALUES (6) ON CONFLICT DO NOTHING;
