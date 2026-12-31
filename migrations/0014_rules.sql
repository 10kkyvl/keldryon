-- Preserve the old queue and match response shape for strict v1 readers.
ALTER TABLE keldryon.game_queue ADD COLUMN IF NOT EXISTS ruleset text NOT NULL DEFAULT 'sparks';
CREATE TABLE IF NOT EXISTS keldryon.match_rules (
    match_id bigint PRIMARY KEY REFERENCES keldryon.matches ON DELETE CASCADE,
    ruleset text NOT NULL
);
CREATE TABLE IF NOT EXISTS keldryon.catalog (
    item text PRIMARY KEY,
    title text NOT NULL
);
INSERT INTO keldryon.catalog(item,title) VALUES ('victory_pin','Victory pin') ON CONFLICT DO NOTHING;

CREATE TABLE IF NOT EXISTS keldryon.item_grants (
    account_id bigint NOT NULL REFERENCES keldryon.accounts(id),
    achievement text NOT NULL,
    match_id bigint NOT NULL REFERENCES keldryon.matches,
    item text NOT NULL REFERENCES keldryon.catalog,
    quantity integer NOT NULL CHECK (quantity BETWEEN 1 AND 1000000),
    granted_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    PRIMARY KEY (account_id, achievement),
    UNIQUE (match_id, achievement)
);
-- Replaying a migration cannot turn a profile write or an unrelated ledger row into a grant.
INSERT INTO keldryon.item_grants(account_id,achievement,match_id,item,quantity,granted_at)
SELECT DISTINCT ON (w.account_id) w.account_id,'first_win',w.match_id,'victory_pin',1,w.created_at
FROM keldryon.wallet_ledger w JOIN keldryon.matches m ON w.match_id=m.match_id
WHERE m.winner_id=w.account_id ORDER BY w.account_id,w.id
ON CONFLICT DO NOTHING;

INSERT INTO keldryon.schema_migrations(version) VALUES (14) ON CONFLICT DO NOTHING;
