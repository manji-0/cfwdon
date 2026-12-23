-- Mastodon `Invite`, reduced to what an admin hands out: one code signs up one
-- person, until it expires. `expires_at` is RFC3339 UTC with milliseconds.
CREATE TABLE IF NOT EXISTS invites (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    code TEXT NOT NULL UNIQUE,
    comment TEXT NOT NULL DEFAULT '',
    expires_at TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
);

-- The sign-up writes its row in the batch that inserts the account. A second
-- use breaks UNIQUE, and an expired or deleted invite breaks NOT NULL (its id
-- subquery is NULL), so either one rolls the account back.
-- The row outlives the account: deleting the account must not free the code.
CREATE TABLE IF NOT EXISTS invite_redemptions (
    invite_id INTEGER NOT NULL UNIQUE,
    account_id TEXT UNIQUE,
    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    FOREIGN KEY (invite_id) REFERENCES invites(id) ON DELETE CASCADE,
    FOREIGN KEY (account_id) REFERENCES accounts(id) ON DELETE SET NULL
);
