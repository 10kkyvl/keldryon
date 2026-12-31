-- One isolated database per project. The policy survives UTC month rollover.
CREATE TABLE IF NOT EXISTS keldryon.budget_policy (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    revision bigint NOT NULL DEFAULT 0 CHECK (revision BETWEEN 0 AND 9007199254740991),
    enabled boolean NOT NULL DEFAULT false,
    cap_cents integer NOT NULL DEFAULT 0 CHECK (cap_cents BETWEEN 0 AND 100000000)
);

INSERT INTO keldryon.budget_policy DEFAULT VALUES ON CONFLICT DO NOTHING;

CREATE TABLE IF NOT EXISTS keldryon.budget_events (
    id bigint GENERATED ALWAYS AS IDENTITY (MAXVALUE 9007199254740991) PRIMARY KEY,
    period text NOT NULL CHECK (period ~ '^[0-9]{4}-(0[1-9]|1[012])$'),
    revision bigint NOT NULL CHECK (revision BETWEEN 1 AND 9007199254740991),
    kind text NOT NULL CHECK (kind IN ('reserve','limit')),
    request_id text COLLATE "C" UNIQUE CHECK (request_id ~ '^[A-Za-z0-9_-]{1,64}$'),
    enabled boolean NOT NULL,
    cap_cents integer NOT NULL CHECK (cap_cents BETWEEN 0 AND 100000000),
    delta_cents integer NOT NULL,
    reserved_cents integer NOT NULL CHECK (reserved_cents BETWEEN 0 AND cap_cents),
    slots integer NOT NULL CHECK (slots >= 0),
    details jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    CHECK (delta_cents BETWEEN 0 AND reserved_cents),
    CHECK ((kind='reserve' AND request_id IS NOT NULL AND delta_cents > 0 AND enabled)
        OR (kind='limit' AND request_id IS NULL AND delta_cents=0))
);

CREATE INDEX IF NOT EXISTS budget_events_latest
    ON keldryon.budget_events(period, id DESC);

-- The last event in this UTC month is the cumulative reservation snapshot.
CREATE OR REPLACE VIEW keldryon.budget_current AS
SELECT p.revision, p.enabled, p.cap_cents, t.period,
       coalesce(e.reserved_cents,0) AS reserved_cents,
       coalesce(e.slots,0) AS slots
FROM keldryon.budget_policy p
CROSS JOIN (SELECT to_char(statement_timestamp() AT TIME ZONE 'UTC','YYYY-MM') AS period) t
LEFT JOIN LATERAL (
    SELECT reserved_cents, slots FROM keldryon.budget_events
    WHERE period=t.period ORDER BY id DESC LIMIT 1
) e ON true;

INSERT INTO keldryon.schema_migrations(version) VALUES (10) ON CONFLICT DO NOTHING;
