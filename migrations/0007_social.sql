CREATE TABLE IF NOT EXISTS keldryon.friendships (
    sender_id bigint NOT NULL REFERENCES keldryon.accounts(id) ON DELETE CASCADE,
    recipient_id bigint NOT NULL REFERENCES keldryon.accounts(id) ON DELETE CASCADE,
    accepted boolean NOT NULL DEFAULT false,
    PRIMARY KEY (sender_id, recipient_id),
    CHECK (sender_id <> recipient_id)
);
CREATE UNIQUE INDEX IF NOT EXISTS friendship_pair ON keldryon.friendships
    (least(sender_id, recipient_id), greatest(sender_id, recipient_id));
CREATE INDEX IF NOT EXISTS friendship_inbox ON keldryon.friendships(recipient_id);

CREATE TABLE IF NOT EXISTS keldryon.groups (
    id bigint GENERATED ALWAYS AS IDENTITY (MAXVALUE 9007199254740991) PRIMARY KEY,
    owner_id bigint NOT NULL REFERENCES keldryon.accounts(id) ON DELETE CASCADE,
    name text NOT NULL CHECK (octet_length(name) BETWEEN 1 AND 64)
);

-- NULL denotes an invitation. Accepted members can read only newer messages.
CREATE TABLE IF NOT EXISTS keldryon.group_members (
    group_id bigint NOT NULL REFERENCES keldryon.groups(id) ON DELETE CASCADE,
    account_id bigint NOT NULL REFERENCES keldryon.accounts(id) ON DELETE CASCADE,
    joined_after bigint CHECK (joined_after >= 0),
    PRIMARY KEY (group_id, account_id)
);
CREATE INDEX IF NOT EXISTS groups_by_account ON keldryon.group_members(account_id);

CREATE TABLE IF NOT EXISTS keldryon.group_messages (
    id bigint GENERATED ALWAYS AS IDENTITY (MAXVALUE 9007199254740991) PRIMARY KEY,
    group_id bigint NOT NULL REFERENCES keldryon.groups(id) ON DELETE CASCADE,
    sender_id bigint NOT NULL REFERENCES keldryon.accounts(id) ON DELETE CASCADE,
    body text NOT NULL CHECK (octet_length(body) BETWEEN 1 AND 1024),
    sent_at timestamptz NOT NULL DEFAULT statement_timestamp()
);
CREATE INDEX IF NOT EXISTS messages_by_group ON keldryon.group_messages(group_id, id);

CREATE TABLE IF NOT EXISTS keldryon.notifications (
    id bigint GENERATED ALWAYS AS IDENTITY (MAXVALUE 9007199254740991) PRIMARY KEY,
    recipient_id bigint NOT NULL REFERENCES keldryon.accounts(id) ON DELETE CASCADE,
    sender_id bigint NOT NULL REFERENCES keldryon.accounts(id) ON DELETE CASCADE,
    kind text NOT NULL CHECK (kind IN ('friend.request', 'friend.accept', 'group.invite', 'group.accept', 'group.kick')),
    group_id bigint REFERENCES keldryon.groups(id) ON DELETE CASCADE,
    unread boolean NOT NULL DEFAULT true
);
CREATE INDEX IF NOT EXISTS notifications_by_recipient ON keldryon.notifications(recipient_id, id);
CREATE INDEX IF NOT EXISTS notifications_by_group ON keldryon.notifications(group_id);

INSERT INTO keldryon.schema_migrations(version) VALUES (7) ON CONFLICT DO NOTHING;
