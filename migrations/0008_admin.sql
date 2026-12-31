CREATE TABLE IF NOT EXISTS keldryon.admin_events (
    id bigint GENERATED ALWAYS AS IDENTITY (MAXVALUE 9007199254740991) PRIMARY KEY,
    action text NOT NULL CHECK (action IN ('disable', 'enable', 'revoke')),
    account_id bigint NOT NULL REFERENCES keldryon.accounts(id) ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    revoked bigint NOT NULL CHECK (revoked >= 0)
);

INSERT INTO keldryon.schema_migrations(version) VALUES (8) ON CONFLICT DO NOTHING;
