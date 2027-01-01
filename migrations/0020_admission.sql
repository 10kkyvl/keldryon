-- A project uses its own database. Negative keys count the whole project
-- and new sign-ins, positive keys pool requests from one player's devices.
CREATE UNLOGGED TABLE IF NOT EXISTS keldryon.request_windows (
    subject bigint PRIMARY KEY,
    expires_at timestamptz NOT NULL,
    used integer NOT NULL CHECK (used BETWEEN 1 AND 6000)
);
CREATE INDEX IF NOT EXISTS request_expiry ON keldryon.request_windows(expires_at);

-- The unique row serializes the threshold check and charge across workers.
-- A denied retry cannot extend the window. No request data is retained.
CREATE OR REPLACE FUNCTION keldryon.take_request(bucket bigint, quota integer)
RETURNS boolean LANGUAGE sql VOLATILE STRICT AS $$
    WITH taken AS (
        INSERT INTO keldryon.request_windows AS w (subject, expires_at, used)
        VALUES (bucket, statement_timestamp() + interval '60 seconds', 1)
        ON CONFLICT (subject) DO UPDATE
        SET used = CASE WHEN w.expires_at <= statement_timestamp() THEN 1 ELSE w.used + 1 END,
            expires_at = CASE WHEN w.expires_at <= statement_timestamp()
                              THEN EXCLUDED.expires_at ELSE w.expires_at END
        WHERE w.expires_at <= statement_timestamp() OR w.used < quota
        RETURNING 1
    )
    SELECT EXISTS (SELECT FROM taken)
$$;

INSERT INTO keldryon.schema_migrations(version) VALUES (20) ON CONFLICT DO NOTHING;
