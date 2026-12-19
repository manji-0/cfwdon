#!/usr/bin/env node
// Production deploy through the cf CLI: build the UI bundles, apply pending
// D1 migrations, then build and upload the Worker. Run inside `nix develop`
// so the Rust toolchain and worker-build are on PATH.
//
//   node scripts/deploy.mjs            # deploy
//   node scripts/deploy.mjs --dry-run  # build and check only; no D1, no upload
import { spawnSync } from "node:child_process";
import path from "node:path";
import { fileURLToPath } from "node:url";

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const dryRun = process.argv.slice(2).includes("--dry-run");
const cf = path.join(repoRoot, "node_modules", ".bin", "cf");

const run = (command, args, cwd = repoRoot) => {
  process.stderr.write(`cfwdon deploy: ${command} ${args.join(" ")}\n`);
  const result = spawnSync(command, args, { cwd, stdio: "inherit" });
  if (result.status !== 0) {
    process.exit(result.status ?? 1);
  }
};

const productionDatabaseId = async () => {
  const { default: config } = await import(path.join(repoRoot, "cloudflare.config.ts"));
  const database = config.worker.env.DB;
  if (database?.type !== "d1" || !database.id) {
    throw new Error("cloudflare.config.ts has no D1 `DB` binding with an id");
  }
  return database.id;
};

run("npm", ["ci", "--no-audit", "--no-fund"]);
run("pnpm", ["install", "--frozen-lockfile"], path.join(repoRoot, "web-ui"));
run("pnpm", ["run", "build"], path.join(repoRoot, "web-ui"));
run("npm", ["ci", "--no-audit", "--no-fund"], path.join(repoRoot, "admin-ui"));
run("npm", ["run", "build"], path.join(repoRoot, "admin-ui"));

if (dryRun) {
  run(cf, ["deploy", "--dry-run"]);
} else {
  // Migrations go first: the new Worker may read columns they add.
  run(cf, ["d1", "migrations", "apply", await productionDatabaseId()]);
  run(cf, ["deploy"]);
}
