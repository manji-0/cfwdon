-- Chosen by scripts/query_search: the cheapest schema for a week of measured
-- production traffic, counting a written row as 1000 rows read.

-- `lower(username) IN (...)` read every account for each rendered mention.
CREATE INDEX IF NOT EXISTS idx_accounts_lower_username
    ON accounts (lower(username));

-- The directory read every account to find the few discoverable ones.
CREATE INDEX IF NOT EXISTS idx_accounts_discoverable_created
    ON accounts (created_at DESC, username)
    WHERE discoverable = 1;

-- Exact row counts, for tables where COUNT(*) is on a public endpoint.
CREATE TABLE IF NOT EXISTS row_counts (
    table_name TEXT PRIMARY KEY,
    count INTEGER NOT NULL
) WITHOUT ROWID;

CREATE TRIGGER IF NOT EXISTS trg_accounts_row_count_insert
AFTER INSERT ON accounts
BEGIN
    UPDATE row_counts SET count = count + 1 WHERE table_name = 'accounts';
END;

CREATE TRIGGER IF NOT EXISTS trg_accounts_row_count_delete
AFTER DELETE ON accounts
BEGIN
    UPDATE row_counts SET count = count - 1 WHERE table_name = 'accounts';
END;

INSERT OR REPLACE INTO row_counts (table_name, count)
SELECT 'accounts', COUNT(*) FROM accounts;

-- Finished jobs stay in the table. Both old indexes covered them, so each
-- status change of each job rewrote two index entries. Queries must repeat the
-- index condition for SQLite to use it.
DROP INDEX IF EXISTS idx_background_jobs_due;
DROP INDEX IF EXISTS idx_background_jobs_type_status;
CREATE INDEX IF NOT EXISTS idx_background_jobs_live
    ON background_jobs (job_type, payload_json)
    WHERE status IN ('pending', 'running', 'failed');

-- No query reads mentions by the author who wrote them.
DROP INDEX IF EXISTS idx_remote_status_mentions_actor_published;
