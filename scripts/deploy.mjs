#!/usr/bin/env node
// Production deploy through the cf CLI: build the UI bundles, apply pending
// D1 migrations, then build and upload the Worker. Run inside `nix develop`
// so the Rust toolchain and worker-build are on PATH.
//
//   node scripts/deploy.mjs            # deploy
//   node scripts/deploy.mjs --dry-run  # build and check only; no D1, no upload
import { spawnSync } from "node:child_process";
import path from "node:path";
import { cfBin as cf, instanceDatabase, repoRoot } from "./lib/cloudflare_config.mjs";

const dryRun = process.argv.slice(2).includes("--dry-run");

const run = (command, args, cwd = repoRoot) => {
  process.stderr.write(`cfwdon deploy: ${command} ${args.join(" ")}\n`);
  const result = spawnSync(command, args, { cwd, stdio: "inherit" });
  if (result.status !== 0) {
    process.exit(result.status ?? 1);
  }
};

// Resolve the database first so a dry run (CI) also catches a config shape
// this script cannot read, before any build.
const database = await instanceDatabase();

run("npm", ["ci", "--no-audit", "--no-fund"]);
run("pnpm", ["install", "--frozen-lockfile"], path.join(repoRoot, "web-ui"));
run("pnpm", ["run", "build"], path.join(repoRoot, "web-ui"));
run("npm", ["ci", "--no-audit", "--no-fund"], path.join(repoRoot, "admin-ui"));
run("npm", ["run", "build"], path.join(repoRoot, "admin-ui"));

if (dryRun) {
  run(cf, ["deploy", "--dry-run"]);
} else {
  // Migrations go first: the new Worker may read columns they add.
  run(cf, ["d1", "migrations", "apply", database.id]);
  run(cf, ["deploy"]);
}
