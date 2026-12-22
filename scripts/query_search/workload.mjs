// The hot D1 queries, their weekly run counts on fedi.manji.app (`wrangler d1
// insights`, 7 days to 2026-12-22), and the alternatives search.mjs may pick.
//   toggles  schema changes that can be on or off, with their undo
//   reads    `sql` is the statement before the search; `variants` must return
//            the same rows; `needs` names toggles a variant cannot run without
//   writes   one run of a write path, and how to undo it
const viewer = "100000000000000000";
const first = async (db, sql, params = []) => (await db.all(sql, params)).results[0];
const index = (name, on) => ({ up: [`CREATE INDEX ${name} ON ${on}`], down: [`DROP INDEX ${name}`] });
const replaceIndex = (name, on, before) => ({
  up: [`DROP INDEX ${name}`, `CREATE INDEX ${name} ON ${on}`],
  down: [`DROP INDEX ${name}`, `CREATE INDEX ${name} ON ${before}`],
});
const dropIndex = (name, on) => ({ up: [`DROP INDEX ${name}`], down: [`CREATE INDEX ${name} ON ${on}`] });
const counter = (table) => ({
  up: [
    "CREATE TABLE IF NOT EXISTS row_counts (table_name TEXT PRIMARY KEY, count INTEGER NOT NULL) WITHOUT ROWID",
    `INSERT INTO row_counts SELECT '${table}', COUNT(*) FROM ${table}`,
    `CREATE TRIGGER trg_${table}_count_insert AFTER INSERT ON ${table} BEGIN UPDATE row_counts SET count = count + 1 WHERE table_name = '${table}'; END`,
    `CREATE TRIGGER trg_${table}_count_delete AFTER DELETE ON ${table} BEGIN UPDATE row_counts SET count = count - 1 WHERE table_name = '${table}'; END`,
  ],
  down: [`DROP TRIGGER trg_${table}_count_insert`, `DROP TRIGGER trg_${table}_count_delete`, "DROP TABLE row_counts"],
});

// ---- home timeline -------------------------------------------------------
const VISIBLE = "('public', 'unlisted', 'private')";
const LOCAL = { source: "local", table: "statuses", author: "account_id", target: "target_account_id", at: "created_at" };
const REMOTE = { source: "remote", table: "remote_statuses", author: "actor_uri", target: "target_actor_uri", at: "published_at" };
// A page: which cursor bounds it has, and whether it reads oldest first.
// `?1` is the viewer, then the bounds present (time, id), then the limit.
const PAGES = {
  "first page": { bounds: [], dir: "DESC" },
  "max_id": { bounds: ["max"], dir: "DESC" },
  "min_id, forward": { bounds: ["min"], dir: "ASC" },
  "since_id": { bounds: ["min"], dir: "DESC" },
  "max_id and since_id": { bounds: ["max", "min"], dir: "DESC" },
};
const bound = (kind, page, t, alias) => {
  const at = page.bounds.indexOf(kind);
  if (at < 0) return "";
  const [time, id] = [`?${2 + 2 * at}`, `?${3 + 2 * at}`];
  const cmp = kind === "max" ? "<" : ">";
  return ` AND ${alias}.${t.at} ${cmp}= ${time} AND (${alias}.${t.at} ${cmp} ${time} OR ${alias}.id ${cmp} ${id})`;
};
const bounds = (page, t, alias) => bound("max", page, t, alias) + bound("min", page, t, alias);
const limitSlot = (page) => `?${2 + 2 * page.bounds.length}`;
const outer = (page, body) => `SELECT source, status_id, timestamp FROM (${body}) ORDER BY timestamp ${page.dir}, status_id ${page.dir} LIMIT ${limitSlot(page)}`;
const own = (page) => `SELECT 'local' AS source, s.id AS status_id, s.created_at AS timestamp FROM statuses s
  WHERE s.account_id = ?1${bounds(page, LOCAL, "s")} ORDER BY s.created_at ${page.dir}, s.id ${page.dir} LIMIT ${limitSlot(page)}`;
const followedLocal = (page) => `SELECT 'local' AS source, s.id AS status_id, s.created_at AS timestamp FROM follows f JOIN statuses s ON s.account_id = f.target_account_id
  WHERE f.follower_account_id = ?1 AND f.state = 'accepted' AND s.visibility IN ${VISIBLE}${bounds(page, LOCAL, "s")}
  ORDER BY s.created_at ${page.dir}, s.id ${page.dir} LIMIT ${limitSlot(page)}`;
const perActor = (page, t, key) => `SELECT '${t.source}' AS source, rs.id AS status_id, rs.${t.at} AS timestamp FROM follows f JOIN ${t.table} rs ON rs.${key} IN (
    SELECT a.${key} FROM ${t.table} a WHERE a.${t.author} = f.${t.target} AND a.visibility IN ${VISIBLE}${bounds(page, t, "a")}
    ORDER BY a.${t.at} ${page.dir}, a.id ${page.dir} LIMIT ${limitSlot(page)})
  WHERE f.follower_account_id = ?1 AND f.state = 'accepted' ORDER BY rs.${t.at} ${page.dir}, rs.id ${page.dir} LIMIT ${limitSlot(page)}`;
// Newest status of each followed author, then the next one of whichever
// author was just taken: SQLite keeps the recursive queue sorted, so the walk
// stops at LIMIT after one seek per author and one per row. A step repeats
// only the bound it walks towards; the row it left already passed the other.
const walk = (page, t) => {
  const next = (author, limits) => `(SELECT a.rowid FROM ${t.table} a WHERE a.${t.author} = ${author} AND a.visibility IN ${VISIBLE}${limits}
      ORDER BY a.${t.at} ${page.dir}, a.id ${page.dir} LIMIT 1)`;
  const [cmp, ahead] = page.dir === "DESC" ? ["<", "min"] : [">", "max"];
  return `WITH RECURSIVE walk(timestamp, status_id, author) AS (
    SELECT s.${t.at}, s.id, s.${t.author} FROM follows f CROSS JOIN ${t.table} s ON s.rowid = ${next(`f.${t.target}`, bounds(page, t, "a"))}
    WHERE f.follower_account_id = ?1 AND f.state = 'accepted'
    UNION ALL
    SELECT s.${t.at}, s.id, s.${t.author} FROM walk w CROSS JOIN ${t.table} s
      ON s.rowid = ${next("w.author", ` AND (a.${t.at}, a.id) ${cmp} (w.timestamp, w.status_id)${bound(ahead, page, t, "a")}`)}
    ORDER BY 1 ${page.dir}, 2 ${page.dir} LIMIT ${limitSlot(page)})
  SELECT '${t.source}' AS source, status_id, timestamp FROM walk`;
};
const wrap = (sql) => `SELECT source, status_id, timestamp FROM (${sql})`;
const homeParams = (page, t, limit) => async (db) => {
  const bind = [viewer];
  const at = async (offset) => await first(db, `SELECT s.${t.at} AS at, s.id FROM ${t.table} s WHERE s.${t.author} IN
    (SELECT ${t.target} FROM follows WHERE follower_account_id = ?1 UNION SELECT ?1) ORDER BY 1 DESC, 2 DESC LIMIT 1 OFFSET ?2`, [viewer, offset]) ?? { at: "2026-12-01T00:00:00Z", id: "0" };
  for (const kind of page.bounds) {
    const row = await at(kind === "max" ? 2 : page.dir === "ASC" ? 400 : 60);
    bind.push(row.at, row.id);
  }
  return [...bind, limit];
};
const homeReads = (t, runs, limit = 80) => Object.fromEntries(Object.entries(PAGES).map(([name, page]) => [`${name}, ${limit}`, {
  runs: name === "first page" ? runs : runs / 60,
  mayBeEmpty: true,
  params: homeParams(page, t, limit),
  sql: outer(page, t === REMOTE ? wrap(perActor(page, t, "id")) : `${wrap(own(page))} UNION ${wrap(followedLocal(page))}`),
  variants: t === REMOTE
    ? { "by rowid": outer(page, wrap(perActor(page, t, "rowid"))), walk: outer(page, wrap(walk(page, t))) }
    : {
        "union all": outer(page, `${wrap(own(page))} UNION ALL ${wrap(followedLocal(page))}`),
        "union, walk": outer(page, `${wrap(own(page))} UNION ${wrap(walk(page, t))}`),
        "union all, walk": outer(page, `${wrap(own(page))} UNION ALL ${wrap(walk(page, t))}`),
        "ordered union all, walk": `SELECT 'local' AS source, s.id AS status_id, s.created_at AS timestamp FROM statuses s WHERE s.account_id = ?1${bounds(page, LOCAL, "s")}
          UNION ALL SELECT source, status_id, timestamp FROM (${walk(page, t)}) ORDER BY timestamp ${page.dir}, status_id ${page.dir} LIMIT ${limitSlot(page)}`,
      },
}]));
const REMOTE_ACTOR_INDEX = "remote_statuses (actor_uri, published_at DESC, id DESC)";

// ---- remote retention ----------------------------------------------------
const unreferenced = ["boost_of_uri", "quote_of_uri", "in_reply_to_uri"].flatMap((column) => ["object_uri", "url"].map((target) =>
  `AND NOT EXISTS (SELECT 1 FROM remote_statuses ref WHERE ref.id != rs.id AND ref.${column} = rs.${target})`)).join("\n  ");
const NO_FOLLOW = `NOT EXISTS (SELECT 1 FROM follows f WHERE f.target_actor_uri = %.actor_uri AND f.state = 'accepted')
  AND NOT EXISTS (SELECT 1 FROM followers fl WHERE fl.actor_uri = %.actor_uri)`;
const noFollow = (alias) => NO_FOLLOW.replaceAll("%", alias);
const STALE = "rs.visibility = 'public' AND rs.published_at < datetime(CURRENT_TIMESTAMP, '-7 days')";

// ---- account statuses ----------------------------------------------------
const STATUS = "id, account_id, visibility, boost_of_uri, created_at";
const cursorCte = `WITH min_cursor AS (SELECT id, created_at FROM (
    SELECT id, created_at FROM statuses WHERE id = ?2
    UNION ALL SELECT id, timestamp AS created_at FROM timeline_cursor_tombstones WHERE id = ?2) LIMIT 1)`;
const accountStatuses = (bound) => `${cursorCte} SELECT ${STATUS} FROM statuses WHERE account_id = ?1 AND ${bound}
  AND visibility IN ('public', 'unlisted') AND boost_of_uri IS NULL ORDER BY created_at ASC, id ASC LIMIT ?3`;

const week = 604800;
const weekOffsets = (table) => `SELECT CAST((strftime('%s', datetime(?1)) - strftime('%s', datetime(created_at))) / ${week} AS INTEGER) AS week_offset, COUNT(*) AS count
  FROM ${table} WHERE datetime(created_at) >= datetime(?2) AND datetime(created_at) < datetime(?3)
  GROUP BY week_offset HAVING week_offset >= 0 AND week_offset < 12`;
const weekParams = () => {
  const day = 86400000;
  const today = Math.floor(Date.now() / day) * day;
  const floor = today - ((new Date(today).getUTCDay() + 6) % 7) * day;
  return [floor, floor - 77 * day, floor + 7 * day].map((t) => new Date(t).toISOString().replace(".000", ""));
};
const activeUsers = (days) => ({
  sql: `SELECT COUNT(DISTINCT account_id) AS count FROM statuses WHERE created_at >= datetime('now', '-${days} days')`,
  params: () => [],
  variants: {
    // One seek per author instead of one row per status.
    "per author": `WITH RECURSIVE authors(id) AS (
        SELECT MIN(account_id) FROM statuses
        UNION ALL SELECT (SELECT MIN(account_id) FROM statuses WHERE account_id > authors.id) FROM authors WHERE authors.id IS NOT NULL)
      SELECT COUNT(*) AS count FROM authors WHERE id IS NOT NULL
        AND EXISTS (SELECT 1 FROM statuses s WHERE s.account_id = authors.id AND s.created_at >= datetime('now', '-${days} days'))`,
    "per account": `SELECT COUNT(*) AS count FROM account_stats a WHERE a.statuses_count > 0
        AND EXISTS (SELECT 1 FROM statuses s WHERE s.account_id = a.account_id AND s.created_at >= datetime('now', '-${days} days'))`,
  },
});

const ACCOUNT = "id, username, display_name, created_at";
const APPROVED = "NOT EXISTS (SELECT 1 FROM pending_account_approvals p WHERE p.account_id = accounts.id)";
const JOB = "id, job_type, payload_json, attempts";
const ACTIVE = "status IN ('pending', 'running')";
const LIVE = "status IN ('pending', 'running', 'failed')";
const remoteInsert = `INSERT INTO remote_statuses (id, actor_uri, object_uri, url, in_reply_to_uri, content_html, visibility, published_at, raw_object_json)
  VALUES ('new', 'https://r0.example/users/a0', 'https://r0.example/new', 'https://r0.example/new', 'https://r0.example/parent', '<p>x</p>', 'public', '2026-12-22T00:00:00Z', '{}')`;

const trends = (join) => `SELECT tag, SUM(statuses_count) AS statuses_count, SUM(accounts_count) AS accounts_count, MAX(last_status_at) AS last_status_at FROM (
    SELECT h.tag AS tag, COUNT(*) AS statuses_count, COUNT(DISTINCT h.account_id) AS accounts_count, MAX(h.created_at) AS last_status_at
    FROM status_hashtags h ${join} statuses s ON s.id = h.status_id WHERE s.visibility = 'public' AND h.created_at >= ?1 GROUP BY h.tag
    UNION ALL SELECT h.tag, COUNT(*), COUNT(DISTINCT h.actor_uri), MAX(h.published_at)
    FROM remote_status_hashtags h ${join} remote_statuses rs ON rs.id = h.status_id WHERE rs.visibility = 'public' AND h.published_at >= ?1 GROUP BY h.tag)
  GROUP BY tag HAVING SUM(statuses_count) >= ?2 ORDER BY statuses_count DESC, accounts_count DESC, last_status_at DESC, tag ASC LIMIT ?3`;

export const groups = {
  accounts: {
    toggles: {
      lower_username: index("s_lower_username", "accounts (lower(username))"),
      lower_username_unique_rows: index("s_lower_username_id", "accounts (lower(username), id)"),
      discoverable: index("s_discoverable", "accounts (created_at DESC, username) WHERE discoverable = 1"),
      created: index("s_created", "accounts (datetime(created_at))"),
      counter: counter("accounts"),
    },
    reads: {
      "mention lookup": {
        runs: 2146,
        sql: `SELECT ${ACCOUNT} FROM accounts WHERE lower(username) IN (SELECT value FROM json_each(?1)) AND ${APPROVED}`,
        ordered: false,
        params: () => ['["user50","user3","nobody"]'],
        variants: { "username unlowered": `SELECT ${ACCOUNT} FROM accounts WHERE username IN (SELECT value FROM json_each(?1)) AND ${APPROVED}` },
      },
      "count accounts": {
        runs: 1280,
        sql: "SELECT COUNT(*) AS count FROM accounts",
        params: () => [],
        variants: { counter: "SELECT count FROM row_counts WHERE table_name = 'accounts'" },
        needs: { counter: ["counter"] },
      },
      "sign-ups by week": { runs: 153, sql: weekOffsets("accounts"), params: weekParams, ordered: false, variants: {
        "one pass": `SELECT value AS week_offset, n AS count FROM (
          SELECT je.value, CASE je.value ${Array.from({ length: 12 }, (_, n) => `WHEN ${n} THEN w${n}`).join(" ")} END AS n
          FROM (SELECT ${Array.from({ length: 12 }, (_, n) => `SUM(o = ${n}) AS w${n}`).join(", ")} FROM (
            SELECT CAST((strftime('%s', datetime(?1)) - strftime('%s', datetime(created_at))) / ${week} AS INTEGER) AS o
            FROM accounts WHERE datetime(created_at) >= datetime(?2) AND datetime(created_at) < datetime(?3))) t
          CROSS JOIN json_each('[0,1,2,3,4,5,6,7,8,9,10,11]') je) WHERE n > 0`,
      } },
      "directory, active": {
        runs: 40,
        sql: `SELECT a.id, COALESCE((SELECT MAX(s.created_at) FROM statuses s WHERE s.account_id = a.id), a.created_at) AS sort_key
          FROM accounts a WHERE a.discoverable = 1 ORDER BY sort_key DESC, a.username ASC LIMIT ?1 OFFSET ?2`,
        params: () => [40, 0],
      },
      "directory, new": {
        runs: 29,
        sql: `SELECT ${ACCOUNT}, created_at AS sort_key FROM accounts WHERE discoverable = 1 ORDER BY sort_key DESC, username ASC LIMIT ?1 OFFSET ?2`,
        params: () => [40, 0],
      },
    },
    writes: [{
      runs: 106,
      statements: [["INSERT INTO accounts (id, username, access_email, display_name) VALUES ('new', 'new', 'new@example.com', '')"]],
      cleanup: ["DELETE FROM accounts WHERE id = 'new'"],
    }],
  },

  statuses: {
    toggles: { counter: counter("statuses") },
    reads: {
      "count statuses": {
        runs: 1162, sql: "SELECT COUNT(*) AS count FROM statuses", params: () => [],
        variants: {
          counter: "SELECT count FROM row_counts WHERE table_name = 'statuses'",
          "account_stats": "SELECT COALESCE(SUM(statuses_count), 0) AS count FROM account_stats",
        },
        needs: { counter: ["counter"] },
      },
      "active month": { runs: 1462, ...activeUsers(28) },
      "active half-year": { runs: 358, ...activeUsers(180) },
      "account statuses, min_id": {
        runs: 323,
        sql: accountStatuses(`EXISTS (SELECT 1 FROM min_cursor WHERE statuses.created_at > min_cursor.created_at
          OR (statuses.created_at = min_cursor.created_at AND statuses.id > min_cursor.id))`),
        params: async (db) => {
          const at = await first(db, "SELECT id FROM statuses WHERE account_id = ?1 ORDER BY created_at DESC, id DESC LIMIT 1 OFFSET 12", [viewer]);
          return [viewer, at.id, 80];
        },
        variants: { "row value": accountStatuses("(statuses.created_at, statuses.id) > (SELECT created_at, id FROM min_cursor)") },
      },
      ...homeReads(LOCAL, 4573),
      ...homeReads(LOCAL, 0, 21),
    },
    writes: [{
      runs: 10,
      statements: [["INSERT INTO statuses (id, account_id, content_html, visibility) VALUES ('new', '100000000000000001', 'x', 'public')"]],
      cleanup: ["DELETE FROM statuses WHERE id = 'new'"],
    }],
  },

  home_remote: {
    toggles: {
      covering: replaceIndex("idx_remote_statuses_actor_published", "remote_statuses (actor_uri, published_at DESC, id DESC, visibility)", REMOTE_ACTOR_INDEX),
    },
    reads: {
      ...homeReads(REMOTE, 4666),
      ...homeReads(REMOTE, 0, 21),
    },
    writes: [{ runs: 1144, statements: [[remoteInsert]], cleanup: ["DELETE FROM remote_statuses WHERE id = 'new'"] }],
  },

  retention: {
    toggles: {},
    reads: {
      // One slice of the hourly purge; the DELETE wraps this SELECT.
      "purge, statuses to delete": {
        runs: 203, ordered: false,
        sql: `SELECT rs.id FROM remote_statuses rs WHERE ${STALE} AND (rs.published_at, rs.id) > ('', '') AND (rs.published_at, rs.id) <= (?1, ?2)
          AND ${noFollow("rs")} ${unreferenced}`,
        params: async (db) => { const r = (await db.all(`SELECT rs.published_at, rs.id FROM remote_statuses rs WHERE ${STALE} ORDER BY rs.published_at, rs.id LIMIT 2000`)).results.at(-1); return [r.published_at, r.id]; },
        variants: {
          "by unfollowed actor": `SELECT rs.id FROM remote_actors ra CROSS JOIN remote_statuses rs ON rs.actor_uri = ra.actor_uri
            WHERE ${noFollow("ra")} AND ${STALE} AND (rs.published_at, rs.id) <= (?1, ?2) ${unreferenced}`,
          // The slice ends at a row past retention, so the cutoff is implied.
          "by unfollowed actor, slice bound only": `SELECT rs.id FROM remote_actors ra CROSS JOIN remote_statuses rs ON rs.actor_uri = ra.actor_uri
            WHERE ${noFollow("ra")} AND rs.visibility = 'public' AND (rs.published_at, rs.id) > ('', '') AND (rs.published_at, rs.id) <= (?1, ?2) ${unreferenced}`,
          "slice bound only": `SELECT rs.id FROM remote_statuses rs WHERE rs.visibility = 'public' AND (rs.published_at, rs.id) > ('', '') AND (rs.published_at, rs.id) <= (?1, ?2)
            AND ${noFollow("rs")} ${unreferenced}`,
          "kept actors as a list": `SELECT rs.id FROM remote_statuses rs WHERE rs.visibility = 'public' AND (rs.published_at, rs.id) > ('', '') AND (rs.published_at, rs.id) <= (?1, ?2)
            AND rs.actor_uri NOT IN (SELECT target_actor_uri FROM follows WHERE state = 'accepted' UNION ALL SELECT actor_uri FROM followers) ${unreferenced}`,
        },
      },
    },
  },

  trends: {
    toggles: {},
    reads: {
      "trending tags": {
        runs: 22, ordered: false, sql: trends("JOIN"), params: () => ["2020-01-01T00:00:00Z", 1, 40],
        variants: { "cross join": trends("CROSS JOIN") },
      },
    },
  },

  jobs: {
    toggles: {
      type_partial: { up: ["DROP INDEX IF EXISTS idx_background_jobs_type_status", `CREATE INDEX s_jobs_active ON background_jobs (job_type, payload_json) WHERE ${ACTIVE}`],
        down: ["DROP INDEX s_jobs_active", "CREATE INDEX IF NOT EXISTS idx_background_jobs_type_status ON background_jobs (job_type, status, next_run_at)"] },
      due_partial: { up: ["DROP INDEX idx_background_jobs_due", "CREATE INDEX idx_background_jobs_due ON background_jobs (status, next_run_at, created_at) WHERE status IN ('pending', 'running', 'failed')"],
        down: ["DROP INDEX idx_background_jobs_due", "CREATE INDEX idx_background_jobs_due ON background_jobs (status, next_run_at, created_at)"] },
      due_drop: dropIndex("idx_background_jobs_due", "background_jobs (status, next_run_at, created_at)"),
      type_live: { up: ["DROP INDEX IF EXISTS idx_background_jobs_type_status", `CREATE INDEX s_jobs_live ON background_jobs (job_type, payload_json) WHERE ${LIVE}`],
        down: ["DROP INDEX s_jobs_live", "CREATE INDEX IF NOT EXISTS idx_background_jobs_type_status ON background_jobs (job_type, status, next_run_at)"] },
    },
    reads: {
      "enqueue, duplicate check": {
        runs: 2179, sql: `SELECT EXISTS (SELECT 1 FROM background_jobs WHERE job_type = ?1 AND payload_json = ?2 AND ${ACTIVE}) AS found`,
        params: () => ["card_unfurl", '{"id":3}'],
        variants: { "live term": `SELECT EXISTS (SELECT 1 FROM background_jobs WHERE job_type = ?1 AND payload_json = ?2 AND ${LIVE} AND ${ACTIVE}) AS found` },
      },
      "claim now": {
        runs: 959, sql: `SELECT id FROM background_jobs WHERE job_type = ?1 AND payload_json = ?2 AND status = 'pending' AND next_run_at <= ?3 ORDER BY next_run_at ASC LIMIT 1`,
        params: () => ["card_unfurl", '{"id":3}', "2099-01-01T00:00:00Z"],
        variants: {
          "active term": `SELECT id FROM background_jobs WHERE job_type = ?1 AND payload_json = ?2 AND ${ACTIVE} AND status = 'pending' AND next_run_at <= ?3 ORDER BY next_run_at ASC LIMIT 1`,
          "live term": `SELECT id FROM background_jobs WHERE job_type = ?1 AND payload_json = ?2 AND ${LIVE} AND status = 'pending' AND next_run_at <= ?3 ORDER BY next_run_at ASC LIMIT 1`,
        },
      },
      "claim due": {
        runs: 163, sql: "SELECT id FROM background_jobs WHERE status = 'pending' AND next_run_at <= ?1 ORDER BY next_run_at ASC LIMIT ?2",
        params: () => ["2099-01-01T00:00:00Z", 50],
        variants: {
          "live term": `SELECT id FROM background_jobs WHERE ${LIVE} AND status = 'pending' AND next_run_at <= ?1 ORDER BY next_run_at ASC LIMIT ?2`,
          "active term": `SELECT id FROM background_jobs WHERE ${ACTIVE} AND status = 'pending' AND next_run_at <= ?1 ORDER BY next_run_at ASC LIMIT ?2`,
        },
      },
      // Admin pages: run counts are not in the statistics, so assume one a day.
      "admin list": {
        runs: 7, sql: `SELECT id, updated_at FROM background_jobs WHERE ${LIVE} ORDER BY updated_at DESC, id LIMIT 100`, params: () => [],
      },
      "admin list, failed": {
        runs: 7, sql: "SELECT id, updated_at FROM background_jobs WHERE status = ?1 ORDER BY updated_at DESC, id LIMIT 100", params: () => ["failed"],
        variants: { "live term": `SELECT id, updated_at FROM background_jobs WHERE ${LIVE} AND status = ?1 ORDER BY updated_at DESC, id LIMIT 100` },
      },
      "reclaim stale": {
        runs: 326, sql: "SELECT id FROM background_jobs WHERE status = 'running' AND attempts + 1 < 5 ORDER BY updated_at ASC LIMIT 100",
        params: () => [], mayBeEmpty: true,
        variants: {
          "live term": `SELECT id FROM background_jobs WHERE ${LIVE} AND status = 'running' AND attempts + 1 < 5 ORDER BY updated_at ASC LIMIT 100`,
          "active term": `SELECT id FROM background_jobs WHERE ${ACTIVE} AND status = 'running' AND attempts + 1 < 5 ORDER BY updated_at ASC LIMIT 100`,
        },
      },
    },
    writes: [{
      runs: 2200,
      statements: [
        ["INSERT INTO background_jobs (id, job_type, payload_json, status, next_run_at) VALUES ('new', 'card_unfurl', '{}', 'pending', '2026-12-22T00:00:00Z')"],
        ["UPDATE background_jobs SET status = 'running', updated_at = '2026-12-22T00:00:01Z' WHERE id = 'new'"],
        ["UPDATE background_jobs SET status = 'completed', updated_at = '2026-12-22T00:00:02Z' WHERE id = 'new'"],
      ],
      cleanup: ["DELETE FROM background_jobs WHERE id = 'new'"],
    }],
  },

  remote_actors: {
    toggles: { domain: index("s_domain", "remote_actors (domain)") },
    reads: {
      "mention lookup": {
        runs: 2313, ordered: false,
        sql: "SELECT actor_uri, username, domain FROM remote_actors WHERE (lower(username) || '@' || lower(domain)) IN (SELECT value FROM json_each(?1))",
        params: (_, variant) => [variant !== "current" && variant !== "username first" ? '[["a9","r9.example"],["a1","r1.example"],["no","where.example"]]' : '["a9@r9.example","a1@r1.example","no@where.example"]'],
        variants: {
          "row value": "SELECT actor_uri, username, domain FROM remote_actors WHERE (lower(username), lower(domain)) IN (SELECT value ->> 0, value ->> 1 FROM json_each(?1))",
          join: `SELECT ra.actor_uri, ra.username, ra.domain FROM json_each(?1) pair
            CROSS JOIN remote_actors ra ON lower(ra.username) = pair.value ->> 0 AND lower(ra.domain) = pair.value ->> 1`,
        },
      },
      "peer domains": {
        runs: 1051, ordered: false,
        sql: "SELECT DISTINCT domain FROM remote_actors WHERE domain IS NOT NULL AND trim(domain) != ''", params: () => [],
        variants: { "skip scan": `WITH RECURSIVE d(domain) AS (SELECT MIN(domain) FROM remote_actors
          UNION ALL SELECT (SELECT MIN(domain) FROM remote_actors WHERE domain > d.domain) FROM d WHERE d.domain IS NOT NULL)
          SELECT domain FROM d WHERE domain IS NOT NULL AND trim(domain) != ''` },
        needs: { "skip scan": ["domain"] },
      },
    },
    writes: [{
      runs: 200,
      statements: [["INSERT INTO remote_actors (actor_uri, username, domain, inbox_uri, public_key_id, public_key_pem) VALUES ('new', 'new', 'new.example', 'i', 'k', 'x')"]],
      cleanup: ["DELETE FROM remote_actors WHERE actor_uri = 'new'"],
    }],
  },
};
