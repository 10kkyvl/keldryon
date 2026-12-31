-- The process key is the only owner. Delegated credentials are not player sessions.
CREATE TABLE IF NOT EXISTS keldryon.staff (
    id bigint GENERATED ALWAYS AS IDENTITY (MAXVALUE 9007199254740991) PRIMARY KEY,
    role text NOT NULL CHECK (role IN ('support', 'operator')),
    token_hash bytea NOT NULL UNIQUE CHECK (octet_length(token_hash) = 32),
    created_at timestamptz NOT NULL DEFAULT statement_timestamp()
);

CREATE TABLE IF NOT EXISTS keldryon.social_blocks (
    viewer_id bigint NOT NULL REFERENCES keldryon.accounts(id) ON DELETE CASCADE,
    player_id bigint NOT NULL REFERENCES keldryon.accounts(id) ON DELETE CASCADE,
    blocked boolean NOT NULL,
    muted boolean NOT NULL,
    PRIMARY KEY (viewer_id, player_id),
    CHECK (viewer_id <> player_id AND (blocked OR muted))
);

-- Per-viewer exclusions expire with the original message, even on disband.
CREATE TABLE IF NOT EXISTS keldryon.message_hides (
    message_id bigint NOT NULL REFERENCES keldryon.group_messages(id) ON DELETE CASCADE,
    viewer_id bigint NOT NULL REFERENCES keldryon.accounts(id) ON DELETE CASCADE,
    PRIMARY KEY (message_id, viewer_id)
);

-- One case per retained message. No extra copy of chat text or reporter identity.
CREATE TABLE IF NOT EXISTS keldryon.chat_reports (
    message_id bigint PRIMARY KEY REFERENCES keldryon.group_messages(id) ON DELETE CASCADE,
    status text NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'dismissed', 'removed')),
    created_at timestamptz NOT NULL DEFAULT statement_timestamp()
);
CREATE INDEX IF NOT EXISTS pending_chat_reports ON keldryon.chat_reports(created_at, message_id)
    WHERE status='pending';

INSERT INTO keldryon.schema_migrations(version) VALUES (11) ON CONFLICT DO NOTHING;
