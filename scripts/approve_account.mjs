#!/usr/bin/env node
// Approve a pending account from the command line, as POST
// /api/v1/admin/accounts/:id/approve does: delete its pending_account_approvals
// row. Use it to approve the first admin, who has no approved account to sign
// in to /admin with yet. See docs/operations/launch-checklist.md#the-first-admin.
//
//   node scripts/approve_account.mjs --local|--remote <username|e-mail>
//
// --local edits the `just worker-dev` database, --remote the deployed one
// (the `DB` binding in cloudflare.config.ts).
import { instanceDatabase } from "./lib/cloudflare_config.mjs";
import { d1Rows } from "./lib/d1.mjs";

const usage = () => {
  process.stderr.write("usage: approve_account.mjs --local|--remote <username|e-mail>\n");
  process.exit(2);
};

let target;
let who;
for (const arg of process.argv.slice(2)) {
  if (arg === "--local" || arg === "--remote") {
    if (target) usage();
    target = arg;
  } else if (arg.startsWith("-") || who) {
    usage();
  } else {
    who = arg;
  }
}
if (!target || !who) usage();

const match = who.includes("@")
  ? "lower(access_email) = lower(?1)"
  : "username = lower(?1)";
const { id } = await instanceDatabase();
const query = (sql) => d1Rows(id, sql, { local: target === "--local", params: [who] });

const accounts = query(`SELECT a.id, a.username, a.access_email,
                               EXISTS (SELECT 1 FROM pending_account_approvals p
                                       WHERE p.account_id = a.id) AS pending
                        FROM accounts a WHERE ${match}`);
if (accounts.length === 0) {
  process.stderr.write(`no local account matches ${who}\n`);
  process.exit(1);
}
if (accounts.length > 1) {
  process.stderr.write(`more than one account matches ${who}; approve by username:\n`);
  for (const account of accounts) process.stderr.write(`${JSON.stringify(account)}\n`);
  process.exit(1);
}
console.log(`account: ${JSON.stringify(accounts[0])}`);

const approved = query(`DELETE FROM pending_account_approvals
                        WHERE account_id = (SELECT id FROM accounts WHERE ${match})
                        RETURNING account_id`);
console.log(approved.length === 0 ? "already approved; nothing to do" : "approved");
