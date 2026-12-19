// Reads cloudflare.config.ts, the Worker configuration `cf` deploys, so
// scripts address the same resources without a second config file.
import path from "node:path";
import { fileURLToPath } from "node:url";

export const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");

export const cfBin = path.join(repoRoot, "node_modules", ".bin", "cf");

export async function loadWorkerConfig() {
  const { default: config } = await import(path.join(repoRoot, "cloudflare.config.ts"));
  const resolved =
    typeof config === "function" ? await config({ mode: undefined, isPreview: false }) : config;
  return resolved.worker;
}

/** The `DB` binding: `{ name, id }` of the instance's D1 database. */
export async function instanceDatabase() {
  const database = (await loadWorkerConfig()).env?.DB;
  if (database?.type !== "d1" || !database.id || !database.name) {
    throw new Error("cloudflare.config.ts has no D1 `DB` binding with a name and id");
  }
  return { name: database.name, id: database.id };
}
