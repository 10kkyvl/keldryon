CREATE TABLE IF NOT EXISTS keldryon.parties (
    id bigint GENERATED ALWAYS AS IDENTITY (MAXVALUE 9007199254740991) PRIMARY KEY,
    leader_id bigint NOT NULL REFERENCES keldryon.accounts(id),
    capacity integer NOT NULL CHECK (capacity BETWEEN 2 AND 8),
    revision bigint NOT NULL DEFAULT 1 CHECK (revision BETWEEN 1 AND 9007199254740991)
);
CREATE TABLE IF NOT EXISTS keldryon.party_members (
    account_id bigint PRIMARY KEY REFERENCES keldryon.accounts(id),
    party_id bigint NOT NULL REFERENCES keldryon.parties(id) ON DELETE CASCADE,
    seat bigint GENERATED ALWAYS AS IDENTITY,
    confirmed boolean NOT NULL DEFAULT false
);
CREATE INDEX IF NOT EXISTS party_seats ON keldryon.party_members(party_id,seat);
CREATE TABLE IF NOT EXISTS keldryon.party_invites (
    party_id bigint NOT NULL REFERENCES keldryon.parties(id) ON DELETE CASCADE,
    sender_id bigint NOT NULL REFERENCES keldryon.accounts(id),
    recipient_id bigint NOT NULL REFERENCES keldryon.accounts(id),
    expires_at timestamptz NOT NULL DEFAULT statement_timestamp() + interval '5 minutes',
    PRIMARY KEY (party_id,recipient_id)
);
CREATE INDEX IF NOT EXISTS party_inbox ON keldryon.party_invites(recipient_id);
INSERT INTO keldryon.schema_migrations(version) VALUES (15) ON CONFLICT DO NOTHING;
