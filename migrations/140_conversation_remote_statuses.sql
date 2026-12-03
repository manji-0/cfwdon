-- Direct statuses received from other servers, filed into conversations.
-- `conversation_statuses` and `conversation_states.last_status_id` reference
-- local `statuses`, so a remote status gets its own link table and column.
-- Both reference `remote_statuses`, so deleting a remote status unlinks it the
-- way deleting a local one does.
CREATE TABLE IF NOT EXISTS conversation_remote_statuses (
    conversation_id TEXT NOT NULL,
    remote_status_id TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (conversation_id, remote_status_id),
    UNIQUE (remote_status_id),
    FOREIGN KEY (conversation_id) REFERENCES conversations(id) ON DELETE CASCADE,
    FOREIGN KEY (remote_status_id) REFERENCES remote_statuses(id) ON DELETE CASCADE
);

-- At most one of `last_status_id` and `last_remote_status_id` is set.
ALTER TABLE conversation_states
    ADD COLUMN last_remote_status_id TEXT REFERENCES remote_statuses(id) ON DELETE SET NULL;
