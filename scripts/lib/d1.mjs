// Runs SQL against a D1 database through `cf d1 raw`, the cf command that
// works both remotely and on local state (`--local`). Get the instance's
// database id from `instanceDatabase()` in ./cloudflare_config.mjs.
import { spawnSync } from "node:child_process";
import { cfBin, repoRoot } from "./cloudflare_config.mjs";

/**
 * The last statement in `sql`: its rows as objects and its `meta` (`changes`,
 * `rows_read`, ...). `params` bind `?1`, `?2`, ... (cf sends them as strings).
 * Earlier statements run but report nothing.
 */
export function d1Run(databaseId, sql, { local = false, params = [], persistTo } = {}) {
  // `--sql=` keeps SQL that starts with a `--` comment from reading as a flag.
  const args = ["d1", "raw", databaseId, `--sql=${sql}`];
  if (params.length > 0) {
    args.push("--params", ...params.map(String));
  }
  if (local) {
    args.push("--local");
    if (persistTo) {
      args.push("--persist-to", persistTo);
    }
  }
  const result = spawnSync(cfBin, args, {
    cwd: repoRoot,
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
    env: { ...process.env, CF_QUIET: "1" },
  });
  if (result.status !== 0) {
    throw new Error(result.stderr || result.stdout || `cf exited with ${result.status}`);
  }
  const last = JSON.parse(result.stdout).at(-1) ?? {};
  const { columns = [], rows = [] } = last.results ?? {};
  return {
    rows: rows.map((row) => Object.fromEntries(columns.map((column, i) => [column, row[i]]))),
    meta: last.meta ?? {},
  };
}

/** Rows of the last statement in `sql`; see `d1Run`. */
export function d1Rows(databaseId, sql, options) {
  return d1Run(databaseId, sql, options).rows;
}
