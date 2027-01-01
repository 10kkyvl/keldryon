-- Service grants inherit the same project, quota and revocation lock as staff.
DO $$
BEGIN
    IF NOT EXISTS (SELECT FROM keldryon.schema_migrations WHERE version=25) THEN
        ALTER TABLE keldryon.staff DROP CONSTRAINT staff_role_check,
            ADD CONSTRAINT staff_role_check CHECK (role IN ('support','operator','dispatcher','identity'));
    END IF;
END $$;

-- Never copy request parameters, bearer digests, player or staff IDs here.
CREATE TABLE IF NOT EXISTS keldryon.incidents (
    id bigint GENERATED ALWAYS AS IDENTITY (MAXVALUE 9007199254740991) PRIMARY KEY,
    operation_id uuid NOT NULL,
    action text NOT NULL,
    role text NOT NULL CHECK (role IN ('owner','operator','support','dispatcher','identity')),
    target_role text CHECK (target_role IN ('operator','support','dispatcher','identity')),
    created_at bigint NOT NULL,
    outcome text NOT NULL,
    UNIQUE (operation_id, outcome)
);
CREATE INDEX IF NOT EXISTS incident_actions ON keldryon.incidents(action,id);
CREATE INDEX IF NOT EXISTS incident_time ON keldryon.incidents(created_at,id);

INSERT INTO keldryon.schema_migrations(version) VALUES (25) ON CONFLICT DO NOTHING;
