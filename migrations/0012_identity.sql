CREATE TABLE IF NOT EXISTS keldryon.identity_links (
    id bigint GENERATED ALWAYS AS IDENTITY (MAXVALUE 9007199254740991) PRIMARY KEY,
    account_id bigint NOT NULL REFERENCES keldryon.accounts(id) ON DELETE CASCADE,
    provider text COLLATE "C" NOT NULL CHECK (provider = 'test'),
    subject_hash bytea NOT NULL CHECK (octet_length(subject_hash) = 32),
    linked_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    UNIQUE (provider, subject_hash)
);

CREATE INDEX IF NOT EXISTS identity_links_account ON keldryon.identity_links(account_id);

-- Unlinking also retires sessions issued through that particular identity.
ALTER TABLE keldryon.sessions ADD COLUMN IF NOT EXISTS identity_id bigint
    REFERENCES keldryon.identity_links(id) ON DELETE CASCADE;
CREATE INDEX IF NOT EXISTS sessions_identity ON keldryon.sessions(identity_id)
    WHERE identity_id IS NOT NULL;

-- Only the trusted local fixture issues proofs. Never seed credentials on migration.
-- A non-null target authorizes linking to that specific account, null allows login only.
CREATE UNLOGGED TABLE IF NOT EXISTS keldryon.test_identity_proofs (
    proof_hash bytea PRIMARY KEY CHECK (octet_length(proof_hash) = 32),
    subject_hash bytea NOT NULL CHECK (octet_length(subject_hash) = 32),
    target_id bigint REFERENCES keldryon.accounts(id) ON DELETE CASCADE,
    issued_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    expires_at timestamptz NOT NULL DEFAULT statement_timestamp() + interval '1 minute',
    CHECK (expires_at > issued_at AND expires_at <= issued_at + interval '1 minute')
);

INSERT INTO keldryon.schema_migrations(version) VALUES (12) ON CONFLICT DO NOTHING;
