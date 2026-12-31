CREATE TABLE IF NOT EXISTS keldryon.accounts (
    id bigint GENERATED ALWAYS AS IDENTITY (MAXVALUE 9007199254740991) PRIMARY KEY,
    name text COLLATE "C" NOT NULL UNIQUE CHECK (name ~ '^[a-z][a-z0-9_]{2,31}$'),
    disabled boolean NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS keldryon.account_secrets (
    account_id bigint PRIMARY KEY REFERENCES keldryon.accounts(id) ON DELETE CASCADE,
    secret_hash bytea NOT NULL CHECK (octet_length(secret_hash) = 32)
);

CREATE TABLE IF NOT EXISTS keldryon.sessions (
    id bigint GENERATED ALWAYS AS IDENTITY (MAXVALUE 9007199254740991) PRIMARY KEY,
    account_id bigint NOT NULL REFERENCES keldryon.accounts(id) ON DELETE CASCADE,
    token_hash bytea NOT NULL UNIQUE CHECK (octet_length(token_hash) = 32),
    created_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    expires_at timestamptz NOT NULL DEFAULT statement_timestamp() + interval '1 hour'
);

CREATE INDEX IF NOT EXISTS sessions_account_id_id ON keldryon.sessions(account_id, id);

INSERT INTO keldryon.schema_migrations(version) VALUES (2) ON CONFLICT DO NOTHING;
