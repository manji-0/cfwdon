// Prints the responses and the stored rows of the status routes, so that two
// builds can be compared with `diff`: who may see or act on which post, every
// action on local and remote posts, the saved and account lists, and what the
// writes leave in the delivery queues. Ids and times are replaced by labels in
// order of first appearance.
import { remoteUri, remoteWorld } from "./remote.mjs";

const base = process.env.BASE ?? "http://localhost:8787";
const names = ["alice", "bob", "carol", "f1", "f2", "f3", "f4", "f5", "f6"];
const ids = Object.fromEntries(names.map((name, i) => [name, String(100000000000000000n + BigInt(i))]));
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const text = (value) => `'${String(value).replaceAll("'", "''")}'`;

const labels = new Map(Object.entries(ids).map(([name, id]) => [id, `<${name}>`]));
const labelled = (value) =>
  value
    .replaceAll(base, "http://HOST")
    .replaceAll(new URL(base).host, "HOST")
    .replace(/\d{4}-\d\d-\d\d[T ][\d:.]+Z?/g, "TS")
    .replace(/[0-9a-f]{24,}|\d{15,}/g, (id) => {
      if (!labels.has(id)) labels.set(id, `<id${labels.size}>`);
      return labels.get(id);
    })
    .replace(/\d{13}/g, "MILLIS");

const call = async (who, method, path, body, headers = {}) => {
  const response = await fetch(base + path, {
    method,
    headers: {
      ...(who ? { Authorization: `Bearer qctoken-${who}` } : {}),
      "CF-Connecting-IP": "203.0.113.7",
      ...(body ? { "Content-Type": "application/json" } : {}),
      ...headers,
    },
    body: body ? JSON.stringify(body) : undefined,
  });
  const raw = await response.text();
  let json;
  try { json = JSON.parse(raw); } catch { json = raw; }
  return { status: response.status, json, link: response.headers.get("Link") };
};
const show = async (label, who, method, path, body, headers) => {
  const { status, json, link } = await call(who, method, path, body, headers);
  console.log(`== ${labelled(label)} | ${who ?? "anonymous"} | ${status}${link ? ` | ${labelled(link)}` : ""}`);
  console.log(labelled(JSON.stringify(json, null, 1)));
  return json;
};
const sql = async (...statements) => {
  const response = await fetch(`${base}/__sql`, { method: "POST", body: JSON.stringify(statements) });
  if (!response.ok) throw new Error(`sql ${response.status} ${await response.text()}`);
  return response.json();
};
const post = async (label, who, body, headers) => {
  const status = await show(`create ${label}`, who, "POST", "/api/v1/statuses", body, headers);
  if (!status?.id) throw new Error(`create ${label} failed`);
  await sleep(150); // created_at orders the lists
  return status;
};

for (const name of names) await call(name, "GET", "/api/v1/accounts/verify_credentials");
await call("alice", "POST", `/api/v1/accounts/${ids.bob}/follow`);
await call("f1", "POST", `/api/v1/accounts/${ids.alice}/follow`);

// Remote followers with a shared and an own inbox, so deliveries are queued.
const remote = remoteWorld(base);
await remote.author(ids.alice);
for (const [n, owner] of [ids.alice, ids.bob].entries()) {
  await sql(
    `INSERT INTO followers (id, account_id, actor_uri, inbox_uri) VALUES ('fw-a${n}', ${text(owner)}, 'https://remote.example/users/rita', 'https://remote.example/inbox')`,
    `INSERT INTO followers (id, account_id, actor_uri, inbox_uri, shared_inbox_uri) VALUES ('fw-b${n}', ${text(owner)}, 'https://other.example/users/omar', 'https://other.example/users/omar/inbox', 'https://other.example/inbox')`,
  );
}
await remote.post("plain", { media: true });
await remote.post("private", {});
await remote.post("mentioning", { mentions: ids.alice });
await sql(`UPDATE remote_statuses SET visibility = 'private' WHERE id = 'remote-private'`);
for (const [id, owner] of [["media-a", ids.bob], ["media-b", ids.bob], ["media-c", ids.carol]]) {
  await sql(`INSERT INTO media_attachments (id, account_id, object_key, content_type) VALUES (${text(id)}, ${text(owner)}, ${text(`k/${id}`)}, 'image/png')`);
}

const made = {};
made.public = await post("public", "bob", { status: "public #qctag @qcalice https://example.com/page" });
made.private = await post("private", "bob", { status: "followers only", visibility: "private" });
made.direct = await post("direct", "bob", { status: "@qccarol direct", visibility: "direct" });
made.poll = await post("poll", "bob", { status: "poll", poll: { options: ["a", "b"], expires_in: 3600 } });
made.media = await post("media", "bob", { status: "media", media_ids: ["media-b", "media-a"], sensitive: true, spoiler_text: "cw" });
made.reply = await post("reply", "bob", { status: "reply", in_reply_to_id: made.public.id });
made.toremote = await post("reply to remote", "bob", { status: "reply to remote", in_reply_to_id: "remote-plain" });
made.tomention = await post("remote mention", "bob", { status: "hi @rita@remote.example @qcalice @nobody" });
made.quote = await post("quote", "carol", { status: "quoting", quoted_status_id: made.public.id });
made.quoteremote = await post("quote remote", "bob", { status: "quoting remote", quoted_status_id: "remote-plain" });
const poll = { options: ["a", "b"], expires_in: 3600 };
made.pollremote = await post("poll to remote", "bob", { status: "@rita@remote.example which", poll });
made.polldirect = await post("direct poll to remote", "bob", { status: "@rita@remote.example which", visibility: "direct", poll });
made.quotemention = await post("quote to remote", "carol", { status: "@rita@remote.example look", quoted_status_id: made.public.id });
for (const [name, body] of [["followers", {}], ["nobody", {}], ["followers quoting", { quoted_status_id: made.public.id }]]) {
  const quote_approval_policy = name.split(" ")[0];
  made[`quotable by ${name}`] = await post(`quotable by ${name}`, "bob", { status: `quotable @qcalice @qccarol #qctag ${name}`, quote_approval_policy, ...body });
}
for (const [name, who] of [["followers", "alice"], ["followers", "carol"], ["nobody", "alice"]]) {
  await show(`quote what ${name} may quote`, who, "POST", "/api/v1/statuses", { status: "may I", quoted_status_id: made[`quotable by ${name}`].id });
}
made.own = await post("own", "alice", { status: "mine :smile:" });
made.directremote = await post("direct remote", "alice", { status: "@rita@remote.example psst", visibility: "direct" });
await post("keyed", "alice", { status: "once" }, { "Idempotency-Key": "k1" });
await post("keyed again", "alice", { status: "once" }, { "Idempotency-Key": "k1" });
await show("unknown media", "bob", "POST", "/api/v1/statuses", { status: "x", media_ids: ["nope"] });
await show("foreign media", "bob", "POST", "/api/v1/statuses", { status: "x", media_ids: ["media-c"] });
await show("attached media", "bob", "POST", "/api/v1/statuses", { status: "x", media_ids: ["media-a"] });
await show("unknown parent", "bob", "POST", "/api/v1/statuses", { status: "x", in_reply_to_id: "nope" });
made.pending = await post("by a later pending author", "f6", { status: "pending author" });
await sql(`INSERT INTO pending_account_approvals (account_id) VALUES (${text(ids.f6)})`);
await call("alice", "POST", "/api/v2/filters", { title: "f", context: ["home", "public", "thread", "account"], keywords_attributes: [{ keyword: "media", whole_word: false }] });
await sleep(1000);

const targets = Object.entries(made).map(([name, status]) => [name, status.id]);
targets.push(["remote plain", "remote-plain"], ["remote private", "remote-private"], ["remote mentioning", "remote-mentioning"], ["unknown", "nope"]);
for (const [name, id] of targets) {
  for (const who of [undefined, "alice", "bob", "carol", "f1"]) {
    await show(`get ${name}`, who, "GET", `/api/v1/statuses/${id}`);
  }
  for (const who of ["alice", "carol"]) {
    for (const action of ["favourite", "bookmark", "reblog", "reblog"]) {
      await show(`${action} ${name}`, who, "POST", `/api/v1/statuses/${id}/${action}`);
    }
  }
  await sleep(300);
}
const byUri = encodeURIComponent(made.public.uri);
await show("get by uri", "alice", "GET", `/api/v1/statuses/${byUri}`);
for (const uri of [made.public.uri, remoteUri("plain"), made.pending.uri]) {
  await show("favourite by uri", "f1", "POST", `/api/v1/statuses/x/favourite?uri=${encodeURIComponent(uri)}`);
}
await show("favourite by id uri", "f2", "POST", `/api/v1/statuses/${byUri}/favourite`);
await show("reblog unlisted", "f2", "POST", `/api/v1/statuses/${made.own.id}/reblog`, { visibility: "unlisted" });
await show("reblog public again", "f2", "POST", `/api/v1/statuses/${made.own.id}/reblog`, { visibility: "public" });
await show("reblog own", "alice", "POST", `/api/v1/statuses/${made.own.id}/reblog`);

const lists = async (when) => {
  for (const kind of ["bookmarks", "favourites"]) {
    const page = await show(`${kind} ${when}`, "alice", "GET", `/api/v1/${kind}`);
    await show(`${kind} ${when} limit`, "alice", "GET", `/api/v1/${kind}?limit=2`);
    await show(`${kind} ${when} carol`, "carol", "GET", `/api/v1/${kind}`);
    if (page.length === 0) throw new Error(`${kind} is empty`);
  }
  for (const who of [undefined, "alice", "bob", "carol"]) {
    for (const query of ["", "?limit=3", "?only_media=true", "?exclude_replies=true", "?exclude_reblogs=true", "?pinned=true", "?tagged=qctag", `?max_id=${made.media.id}`, `?min_id=${made.media.id}&limit=2`]) {
      await show(`bob's statuses ${when} ${query}`, who, "GET", `/api/v1/accounts/${ids.bob}/statuses${query}`);
    }
  }
  await show(`alice's statuses ${when}`, "carol", "GET", `/api/v1/accounts/${ids.alice}/statuses`);
  const list = (await call("alice", "POST", "/api/v1/lists", { title: when })).json.id;
  await call("alice", "POST", `/api/v1/lists/${list}/accounts`, { account_ids: [ids.bob] });
  await show(`list ${when}`, "alice", "GET", `/api/v1/timelines/list/${list}`);
  await show(`list ${when} paged`, "alice", "GET", `/api/v1/timelines/list/${list}?max_id=${made.media.id}&limit=2`);
};
for (const who of ["alice", "carol"]) {
  for (const q of ["QUOTABLE", "followers only", "plain", "from:qcbob quotable", "from:rita@remote.example plain", "zzz"]) {
    const { status, json } = await call(who, "GET", `/api/v2/search?type=statuses&q=${encodeURIComponent(q)}`);
    console.log(`== search ${q} | ${who} | ${status} | ${labelled(JSON.stringify(json.statuses.map(({ account, content }) => [account.acct, content.replace(/<[^>]+>/g, "")]).sort()))}`);
  }
}
await show("pin", "bob", "POST", `/api/v1/statuses/${made.public.id}/pin`);

// Every list must state the quote policy the post itself states: a list whose
// SQL leaves the column out silently says "public".
await call("bob", "POST", `/api/v1/statuses/${made["quotable by followers"].id}/pin`);
await call("alice", "POST", `/api/v1/accounts/${ids.bob}/follow`, { notify: true });
const policyList = (await call("alice", "POST", "/api/v1/lists", { title: "policy" })).json.id;
await call("alice", "POST", `/api/v1/lists/${policyList}/accounts`, { account_ids: [ids.bob] });
for (const who of [undefined, "alice", "bob", "carol"]) {
  const alone = new Map();
  for (const [name, id] of Object.entries(made).filter(([name]) => name.startsWith("quotable")).map(([name, { id }]) => [name, id])) {
    alone.set(id, [name, JSON.stringify((await call(who, "GET", `/api/v1/statuses/${id}`)).json.quote_approval)]);
  }
  for (const path of [
    "timelines/public?local=true&limit=40", "timelines/public?limit=40", "timelines/tag/qctag?limit=40", `accounts/${ids.bob}/statuses?limit=40`,
    `accounts/${ids.bob}/statuses?pinned=true`, `statuses/${made.public.id}/quotes`,
    ...(who ? ["timelines/home?limit=40", "notifications?limit=80", "bookmarks?limit=40", "favourites?limit=40"] : []),
    ...(who === "alice" ? [`timelines/list/${policyList}?limit=40`] : []),
    ...(who ? ["../v2/search?q=quotable&type=statuses&limit=40"] : []),
  ]) {
    const { status, json } = await call(who, "GET", `/api/v1/${path}`);
    const seen = new Map();
    const visit = (value) => {
      if (Array.isArray(value)) return value.forEach(visit);
      if (!value || typeof value !== "object") return;
      if (alone.has(value.id) && value.quote_approval) {
        const [name, expected] = alone.get(value.id);
        const actual = JSON.stringify(value.quote_approval);
        seen.set(name, actual === expected ? "same" : `DIFFERS ${actual} from ${expected}`);
      }
      Object.values(value).forEach(visit);
    };
    visit(json);
    console.log(`== quote policy | ${who ?? "anonymous"} | ${labelled(path)} | ${status} | ${JSON.stringify([...seen].sort())}`);
  }
}
await lists("before");
// Hide what alice saved: a revoked follow, a pending author.
await call("alice", "POST", `/api/v1/accounts/${ids.bob}/unfollow`);
await sql(`INSERT INTO pending_account_approvals (account_id) VALUES (${text(ids.carol)})`);
await lists("hidden");
await sql(`DELETE FROM pending_account_approvals WHERE account_id = ${text(ids.carol)}`);

for (const [name, id] of targets) {
  await show(`mute ${name}`, "alice", "POST", `/api/v1/statuses/${id}/mute`);
  await show(`get muted ${name}`, "alice", "GET", `/api/v1/statuses/${id}`);
  await show(`context ${name}`, "alice", "GET", `/api/v1/statuses/${id}/context`);
  await show(`history ${name}`, "alice", "GET", `/api/v1/statuses/${id}/history`);
  await show(`source ${name}`, "bob", "GET", `/api/v1/statuses/${id}/source`);
  for (const action of ["unfavourite", "unbookmark", "unreblog"]) {
    await show(`${action} ${name}`, "alice", "POST", `/api/v1/statuses/${id}/${action}`);
  }
}
await sleep(2000);

const dump = async (table, columns) => {
  const [rows] = await sql(`SELECT ${columns} FROM ${table} ORDER BY rowid`);
  console.log(`== table ${table} | ${rows.length}`);
  console.log(rows.map((row) => labelled(JSON.stringify(row))).sort().join("\n"));
};
await dump("statuses", "id, account_id, ap_id, in_reply_to_id, in_reply_to_account_id, boost_of_uri, quote_of_uri, quote_state, quoted_account_id, visibility, application_id, card_json");
await dump("outbox_deliveries", "account_id, status_id, activity_id, activity_type, target_inbox, payload_json");
await dump("outbound_activities", "account_id, activity_id, activity_type, target_actor_uri, target_inbox, payload_json");
await dump("reblogs", "account_id, status_id, remote_status_id, target_uri, visibility, ap_activity_id, notified_account_id");
await dump("favourites", "account_id, status_id, remote_status_id, target_uri, ap_activity_id, notified_account_id");
await dump("bookmarks", "account_id, status_id, remote_status_id, target_uri");
await dump("status_mentions", "status_id, mention_key, account_id, actor_uri, acct");
await dump("status_hashtags", "status_id, tag, account_id");
await dump("status_polls", "status_id, multiple, hide_totals");
await dump("media_attachments", "id, status_id");
await dump("background_jobs", "job_type, payload_json");
