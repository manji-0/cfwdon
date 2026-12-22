// Exhaustive search for the cheapest D1 schema and SQL of each hot query.
//   node scripts/query_search/search.mjs [group ...]
// For each group in workload.mjs it tries every subset of the index and
// trigger toggles, and within it every way to write each query, on the real
// D1 engine (workerd). It ranks the subsets by what a week of the measured
// production traffic would bill:
//   score = rows read + 1000 x rows written  ($0.001 and $1 per million)
// A way to write a query is rejected when its result differs from the current
// SQL on any data shape, or when it reads more than the current plan does on
// a shape other than `prod`.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readdirSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Miniflare, convertV4MiniflareOptions } from "miniflare";
import { groups } from "./workload.mjs";

const WRITE_WEIGHT = 1000;
const SHAPES = ["prod", "wide", "local", "sparse"];
const here = import.meta.dirname;

const open = async (shape) => {
  const dir = mkdtempSync(join(tmpdir(), "query-search-"));
  const options = {
    ...convertV4MiniflareOptions({
      modules: true,
      script: "export default { fetch: () => new Response('') }",
      compatibilityDate: "2026-01-01",
      d1Databases: { DB: "search" },
    }),
    resourcePersistencePath: dir,
  };
  // The first query makes workerd create the file; the dataset then fills it.
  let mf = new Miniflare(options);
  await (await mf.getD1Database("DB")).prepare("SELECT 1").all();
  await mf.dispose();
  const file = readdirSync(dir, { recursive: true }).find((f) => f.endsWith(".sqlite") && !f.endsWith("metadata.sqlite"));
  execFileSync("python3", [join(here, "dataset.py"), join(dir, file), shape]);
  mf = new Miniflare(options);
  const db = await mf.getD1Database("DB");
  return {
    shape,
    all: (sql, params = []) => db.prepare(sql).bind(...params).all(),
    close: async () => {
      await mf.dispose();
      rmSync(dir, { recursive: true });
    },
  };
};

const subsets = (names) =>
  Array.from({ length: 2 ** names.length }, (_, bits) => names.filter((_, i) => bits & (1 << i)));
const ddl = async (db, statements) => {
  for (const sql of statements) await db.all(sql);
};
const canonical = (rows, ordered) => {
  const lines = rows.map((r) => JSON.stringify(r));
  return (ordered ? lines : lines.sort()).join("\n");
};

const args = process.argv.slice(2);
const verbose = args.includes("-v");
const wanted = args.filter((a) => a !== "-v");
for (const name of wanted) assert.ok(groups[name], `unknown group ${name}`);
const selected = Object.entries(groups).filter(([name]) => !wanted.length || wanted.includes(name));
const dbs = await Promise.all(SHAPES.map(open));

for (const [name, group] of selected) {
  const toggles = Object.keys(group.toggles);
  const results = [];
  const expected = {}; // `${shape}/${read}` -> { rows, read } of the current SQL and schema
  const mismatches = new Set();
  for (const on of subsets(toggles)) {
    for (const db of dbs) await ddl(db, on.flatMap((t) => group.toggles[t].up));
    const entry = { on, score: 0, reads: {}, writes: 0 };
    for (const [label, read] of Object.entries(group.reads)) {
      let best;
      for (const [variant, sql] of Object.entries({ current: read.sql, ...read.variants })) {
        const needs = read.needs?.[variant] ?? [];
        if (!needs.every((t) => on.includes(t))) continue;
        const cost = {};
        let ok = true;
        for (const db of dbs) {
          const params = await read.params(db, variant);
          const key = `${db.shape}/${label}`;
          let result;
          try {
            result = await db.all(sql, params);
          } catch (error) {
            throw new Error(`${name}/${label}/${variant}: ${error.message}`);
          }
          const rows = canonical(result.results, read.ordered ?? true);
          cost[db.shape] = result.meta.rows_read;
          if (on.length === 0 && variant === "current") {
            assert.ok(result.results.length > 0 || read.mayBeEmpty, `${key} returned nothing: it proves nothing`);
            expected[key] = { rows, read: result.meta.rows_read };
          }
          if (rows !== expected[key].rows) {
            mismatches.add(`${label}/${variant} on ${db.shape}`);
            ok = false;
          } else if (db.shape !== "prod" && result.meta.rows_read > expected[key].read * 1.05 + 5) {
            ok = ok && variant === "current";
          }
        }
        if (verbose) console.log(`    [${on}] ${label}/${variant}`, cost, ok ? "" : "rejected");
        if (ok && (!best || cost.prod < best.cost.prod)) best = { variant, cost };
      }
      entry.reads[label] = best;
      entry.score += best.cost.prod * read.runs;
    }
    for (const write of group.writes ?? []) {
      let written = 0;
      let read = 0;
      for (const [sql, params] of write.statements) {
        const { meta } = await dbs[0].all(sql, params ?? []);
        written += meta.rows_written;
        read += meta.rows_read;
      }
      for (const sql of write.cleanup) for (const db of dbs.slice(0, 1)) await db.all(sql);
      entry.writes += written * write.runs;
      entry.score += (WRITE_WEIGHT * written + read) * write.runs;
    }
    results.push(entry);
    for (const db of dbs) await ddl(db, [...on].reverse().flatMap((t) => group.toggles[t].down));
  }
  const base = results[0];
  const baseScore = Object.entries(group.reads).reduce((sum, [label, read]) => sum + expected[`prod/${label}`].read * read.runs, 0)
    + base.score - Object.entries(group.reads).reduce((sum, [label, read]) => sum + base.reads[label].cost.prod * read.runs, 0);
  results.sort((a, b) => a.score - b.score || a.on.length - b.on.length);
  const show = (n) => Math.round(n).toLocaleString("en-US");
  console.log(`\n## ${name}: ${results.length} schemas; current score ${show(baseScore)}/week`);
  for (const r of results.slice(0, 4)) {
    console.log(`  ${show(r.score).padStart(12)}  (${(100 * (r.score / baseScore - 1)).toFixed(1)}%, writes ${show(r.writes)})  ${r.on.join(" + ") || "(no schema change)"}`);
  }
  for (const [label, best] of Object.entries(results[0].reads)) {
    const change = SHAPES.map((s) => `${s} ${expected[`${s}/${label}`].read}→${best.cost[s]}`).join(", ");
    console.log(`     ${label}: ${best.variant}  ${change}`);
  }
  if (mismatches.size) console.log(`  rejected, different result: ${[...mismatches].join("; ")}`);
}
await Promise.all(dbs.map((db) => db.close()));
