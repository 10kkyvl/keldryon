-- Losing an unfinished change leaves the established login intact.
CREATE UNLOGGED TABLE IF NOT EXISTS keldryon.secret_rotations (
    account_id bigint PRIMARY KEY REFERENCES keldryon.accounts(id) ON DELETE CASCADE,
    session_id bigint NOT NULL UNIQUE REFERENCES keldryon.sessions(id) ON DELETE CASCADE,
    secret_hash bytea NOT NULL CHECK (octet_length(secret_hash) = 32),
    expires_at timestamptz NOT NULL DEFAULT statement_timestamp() + interval '5 minutes'
);

ALTER TABLE keldryon.identity_links DROP CONSTRAINT IF EXISTS identity_links_provider_check;
ALTER TABLE keldryon.identity_links ADD CONSTRAINT identity_links_provider_check
    CHECK (provider IN ('test', 'studio'));

-- A login is bound to an existing link. Deleting it also retires unused login proofs.
-- A proof without a link can only add a link on the specified account.
CREATE UNLOGGED TABLE IF NOT EXISTS keldryon.studio_identity_proofs (
    proof_hash bytea PRIMARY KEY CHECK (octet_length(proof_hash) = 32),
    subject_hash bytea NOT NULL CHECK (octet_length(subject_hash) = 32),
    account_id bigint NOT NULL REFERENCES keldryon.accounts(id) ON DELETE CASCADE,
    link_id bigint REFERENCES keldryon.identity_links(id) ON DELETE CASCADE,
    issued_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    expires_at timestamptz NOT NULL DEFAULT statement_timestamp() + interval '1 minute',
    CHECK (expires_at > issued_at AND expires_at <= issued_at + interval '1 minute')
);
CREATE INDEX IF NOT EXISTS studio_proof_account ON keldryon.studio_identity_proofs(account_id);
CREATE INDEX IF NOT EXISTS studio_proof_link ON keldryon.studio_identity_proofs(link_id)
    WHERE link_id IS NOT NULL;

INSERT INTO keldryon.schema_migrations(version) VALUES (17) ON CONFLICT DO NOTHING;
