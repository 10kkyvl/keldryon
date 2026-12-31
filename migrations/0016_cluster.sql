-- One row per configured logical name. Only the current process can renew it.
CREATE TABLE IF NOT EXISTS keldryon.cluster_nodes (
    name text COLLATE "C" PRIMARY KEY CHECK (name ~ '^[a-z][a-z0-9-]{0,31}$'),
    region text COLLATE "C" NOT NULL CHECK (region ~ '^[a-z][a-z0-9-]{0,15}$'),
    slots integer NOT NULL CHECK (slots BETWEEN 1 AND 10000),
    node text COLLATE "C" NOT NULL UNIQUE CHECK (node ~ '^[0-9a-f]{32}$'),
    generation bigint NOT NULL DEFAULT 1 CHECK (generation BETWEEN 1 AND 9007199254740991),
    expires_at timestamptz NOT NULL,
    drain_until timestamptz
);

-- A null region retains the original two-second, claim-on-write semantics.
ALTER TABLE keldryon.match_leases ADD COLUMN IF NOT EXISTS region text COLLATE "C"
    CHECK (region ~ '^[a-z][a-z0-9-]{0,15}$');

-- A terminal match has no slot. Counting live assignments avoids a second
-- mutable counter and a cleanup job for abandoned ready checks and turns.
CREATE OR REPLACE VIEW keldryon.cluster_capacity AS
SELECT n.*, n.expires_at > statement_timestamp() AS alive, occupied.active,
       CASE WHEN n.expires_at > statement_timestamp() AND n.drain_until IS NULL
            THEN greatest(n.slots - occupied.active, 0) ELSE 0 END AS free
FROM keldryon.cluster_nodes n
CROSS JOIN LATERAL (
    SELECT count(*) AS active
    FROM keldryon.match_leases l JOIN keldryon.matches m USING (match_id)
    WHERE l.owner = n.node AND l.region IS NOT NULL AND m.deadline > statement_timestamp()
) occupied;

INSERT INTO keldryon.schema_migrations(version) VALUES (16) ON CONFLICT DO NOTHING;
