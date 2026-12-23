-- Sign-ups per week, for the public instance activity endpoint. Most accounts
-- fall inside its 12 weeks, so an index on accounts.created_at would still
-- read almost all of them. `week` is the Monday (UTC) the week starts on.
CREATE TABLE IF NOT EXISTS account_signup_weeks (
    week TEXT PRIMARY KEY,
    count INTEGER NOT NULL
) WITHOUT ROWID;

CREATE TRIGGER IF NOT EXISTS trg_accounts_signup_week_insert
AFTER INSERT ON accounts
BEGIN
    INSERT INTO account_signup_weeks (week, count)
    VALUES (date(NEW.created_at, 'weekday 0', '-6 days'), 1)
    ON CONFLICT (week) DO UPDATE SET count = count + 1;
END;

CREATE TRIGGER IF NOT EXISTS trg_accounts_signup_week_delete
AFTER DELETE ON accounts
BEGIN
    UPDATE account_signup_weeks SET count = count - 1
    WHERE week = date(OLD.created_at, 'weekday 0', '-6 days');
END;

INSERT OR REPLACE INTO account_signup_weeks (week, count)
SELECT date(created_at, 'weekday 0', '-6 days') AS week, COUNT(*)
FROM accounts
GROUP BY week;
