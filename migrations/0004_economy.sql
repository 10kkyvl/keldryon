CREATE TABLE IF NOT EXISTS keldryon.wallet_ledger (
    match_id bigint PRIMARY KEY CHECK (match_id BETWEEN 1 AND 9007199254740991),
    account_id bigint NOT NULL REFERENCES keldryon.accounts (id)
        CHECK (account_id BETWEEN 1 AND 9007199254740991),
    -- Even if one player earns all rewards, the coin sum fits a JS safe integer.
    id bigint GENERATED ALWAYS AS IDENTITY (MAXVALUE 900719925474099) UNIQUE,
    coins integer NOT NULL DEFAULT 10 CHECK (coins = 10),
    points integer NOT NULL DEFAULT 1 CHECK (points = 1),
    created_at timestamptz NOT NULL DEFAULT statement_timestamp()
);

CREATE INDEX IF NOT EXISTS wallet_ledger_history
    ON keldryon.wallet_ledger (account_id, id DESC);

CREATE OR REPLACE FUNCTION keldryon.award_match(winner bigint, game_id bigint)
RETURNS boolean LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO keldryon.wallet_ledger (match_id, account_id)
    VALUES (game_id, winner) ON CONFLICT (match_id) DO NOTHING;
    IF FOUND THEN
        RETURN true;
    END IF;

    -- A second statement sees the row even if the insert waited on another commit.
    RETURN EXISTS (
        SELECT FROM keldryon.wallet_ledger
        WHERE match_id = game_id AND account_id = winner
    );
END;
$$;

CREATE OR REPLACE VIEW keldryon.leaderboard AS
SELECT row_number() OVER (ORDER BY sum(w.points) DESC, w.account_id) AS rank,
       w.account_id, a.name, sum(w.points) AS score
FROM keldryon.wallet_ledger w
JOIN keldryon.accounts a ON a.id = w.account_id
WHERE NOT a.disabled
GROUP BY w.account_id, a.name;

INSERT INTO keldryon.schema_migrations (version) VALUES (4)
ON CONFLICT DO NOTHING;
