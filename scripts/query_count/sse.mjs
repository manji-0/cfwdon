// D1 cost of server-sent-event streams: the poll that runs on connect, a poll
// with nothing new, and the payloads of the events that follow. run.sh turns
// StreamHub off for this scenario, so the D1 polls run every 3 s and emit the
// events; with the hub, the same polls run on connect and every 30 s.
// Prints QUERY_COUNT_ROW and SHAPE lines like scenario.mjs. ONLY=<label> runs
// one stream.
import assert from "node:assert/strict";
import { remoteAccountId, remoteUri, remoteWorld } from "./remote.mjs";

const base = process.env.BASE ?? "http://localhost:8787";
const names = ["alice", "bob", "carol"];
const tok = Object.fromEntries(names.map((n) => [n, `qctoken-${n}`]));
const ids = Object.fromEntries(names.map((n, i) => [n, String(100000000000000000n + BigInt(i))]));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const headers = (who) => ({ Authorization: `Bearer ${tok[who]}`, "CF-Connecting-IP": "203.0.113.7" });
const call = async (who, method, path, body) => {
  const r = await fetch(base + path, {
    method,
    headers: { ...headers(who), ...(body ? { "Content-Type": "application/json" } : {}) },
    body: body ? JSON.stringify(body) : undefined,
  });
  const text = await r.text();
  assert.ok(r.status < 400, `${method} ${path} ${r.status} ${text.slice(0, 200)}`);
  return JSON.parse(text);
};
const qc = async () => (await fetch(base + "/__qc")).json();
const row = (label, items, t) =>
  console.log(`QUERY_COUNT_ROW|${label}|200|${items}|${t.statements}|${t.rounds}|${t.batches}|0|${t.rowsRead}|${t.rowsWritten}|${t.doRequests}|${t.queueMessages}|${t.kvReads}|${t.kvWrites}|${t.workflowCreates}`);
// Everything one poll costs: wait for its first statement, then for D1 to go
// quiet. Polls start 3 s after the last one ended.
const poll = async () => {
  let total = await qc();
  while (total.statements === 0) {
    await sleep(100);
    total = await qc();
  }
  for (let quiet = 0; quiet < 1000; quiet += 200) {
    await sleep(200);
    const next = await qc();
    for (const [key, value] of Object.entries(next)) if (typeof value === "number") total[key] += value;
    if (next.statements > 0) quiet = 0;
  }
  return total;
};
// A closed stream polls on for a while. Wait until none has for longer than
// the 3 s poll interval, so the next row counts one stream.
const drain = async () => {
  await qc();
  for (let quiet = 0; quiet < 3600; quiet += 300) {
    await sleep(300);
    if ((await qc()).statements > 0) quiet = 0;
  }
};
const sorted = (v) =>
  Array.isArray(v) ? v.map(sorted)
  : v && typeof v === "object" ? Object.fromEntries(Object.keys(v).sort().map((k) => [k, sorted(v[k])]))
  : v;
const stable = (v) => JSON.stringify(sorted(v), null, 1).replace(/\d{4}-\d\d-\d\dT[\d:.]+Z?/g, "TS").replace(/[0-9a-f]{32}/g, "H").replace(/\d{15,}/g, "N");

const connect = async (path) => {
  const abort = new AbortController();
  const response = await fetch(`${base}/api/v1/streaming/${path}`, { headers: headers("alice"), signal: abort.signal });
  assert.equal(response.status, 200);
  const events = [];
  // The comments of the D1 poll loop: without one, the hub is still serving.
  let polled = false;
  let recycled = false;
  (async () => {
    let buffer = "";
    const decoder = new TextDecoder();
    for await (const chunk of response.body) {
      buffer += decoder.decode(chunk, { stream: true });
      const frames = buffer.split("\n\n");
      buffer = frames.pop();
      for (const frame of frames) {
        polled ||= frame.startsWith(": thump");
        recycled ||= frame.startsWith(": stream=recycle");
        const field = (name) => frame.split("\n").find((line) => line.startsWith(`${name}: `))?.slice(name.length + 2);
        if (field("event")) events.push({ event: field("event"), data: field("data") });
      }
    }
  })().catch(() => {});
  return { events, polled: () => polled, recycled: () => recycled, close: () => abort.abort() };
};

for (const n of names) await call(n, "GET", "/api/v1/accounts/verify_credentials");
await call("alice", "POST", `/api/v1/accounts/${ids.bob}/follow`);
await call("alice", "POST", `/api/v1/accounts/${ids.carol}/follow`);
const post = async (who, body) => (await call(who, "POST", "/api/v1/statuses", body)).id;
const own = await post("alice", { status: "alice writes" });
const bobs = [];
for (let n = 0; n < 15; n++) bobs.push(await post("bob", { status: n % 3 === 0 ? `post ${n} #qctag @qcalice` : `post ${n}` }));
for (const s of bobs.slice(0, 3)) await call("carol", "POST", `/api/v1/statuses/${s}/reblog`);
await post("bob", { status: "@qcalice dm", visibility: "direct" });
const list = (await call("alice", "POST", "/api/v1/lists", { title: "qc" })).id;
await call("alice", "POST", `/api/v1/lists/${list}/accounts`, { account_ids: [ids.bob, ids.carol] });
await sleep(1000);

const remote = remoteWorld(base);
await remote.author(ids.alice);
await remote.post("old", { content: "before the streams" });

const channels = [["user", "user"], ["public", "public"], ["public:media", "public/media"], ["hashtag", "hashtag?tag=qctag"], ["list", `list?list=${list}`], ["direct", "direct"]]
  .filter(([label]) => !process.env.ONLY || process.env.ONLY === label);
for (const [label, path] of channels) {
  await drain();
  const stream = await connect(path);
  row(`sse ${label}: connect`, stream.events.length, await poll());
  assert.equal(stream.events.length, 0, "the first poll emits nothing");
  if (label === channels[0][0]) row(`sse ${label}: idle poll`, stream.events.length, await poll());
  stream.close();
}

// Payloads: every stream open at once, and a pause between posts because the
// cursor only sees posts from a later second.
const open = async (wanted) => {
  const streams = await Promise.all(wanted.map(async ([label, path]) => [label, await connect(path)]));
  await sleep(5000);
  return streams;
};
const printAll = (streams, prefix) => {
  for (const [label, stream] of streams) {
    assert.ok(stream.polled(), `${label} was served by polling`);
    // The server ends a stream once its isolate has run 900 D1 statements.
    if (stream.recycled()) console.log(`SSE_RECYCLED|${label}|after ${stream.events.length} events`);
    for (const { event, data } of stream.events) {
      let value = data;
      try { value = JSON.parse(data); } catch {}
      console.log(`SHAPE|${prefix} ${label}|${event}|${stable(value)}`);
    }
    stream.close();
  }
};
const live = await open(channels);
const plain = await post("bob", { status: "live #qctag" });
await remote.post("live", { content: "remote live #qctag", tag: "qctag", media: true, mentions: ids.alice });
await sleep(5000);
await post("carol", { status: "live reply #qctag", in_reply_to_id: plain });
await post("carol", { status: "live quote #qctag", quoted_status_id: own });
await remote.post("reply", { replyTo: remoteUri("live"), quoteOf: remoteUri("old") });
await sleep(5000);
await call("carol", "POST", `/api/v1/statuses/${plain}/reblog`);
await remote.post("boost", { boostOf: remoteUri("old") });
await post("bob", { status: "@qcalice live dm", visibility: "direct" });
await call("bob", "PUT", `/api/v1/statuses/${bobs.at(-1)}`, { status: "edited" });
await call("bob", "DELETE", `/api/v1/statuses/${bobs[3]}`);
await sleep(8000);
printAll(live, "sse");

// What a viewer hides: a muted local author, a muted remote author, a muted
// thread, and a keyword filter (which marks the status and keeps it).
await call("alice", "POST", `/api/v1/accounts/${ids.carol}/mute`, {});
await call("alice", "POST", `/api/v1/accounts/${remoteAccountId}/mute`, {});
await call("alice", "POST", `/api/v1/statuses/${own}/mute`, {});
await call("alice", "POST", "/api/v2/filters", { title: "f", context: ["home", "public"], keywords_attributes: [{ keyword: "zebra", whole_word: true }] });
// One stream at a time: a stream that spends the isolate's 900 statements ends all.
for (const channel of channels.filter(([label]) => label !== "direct")) {
  await drain();
  const hidden = await open([channel]);
  await post("bob", { status: "a zebra #qctag" });
  await post("carol", { status: "from a muted author #qctag" });
  await post("bob", { status: "in a muted thread #qctag", in_reply_to_id: own });
  await remote.post(`muted ${channel[0]}`, { content: "muted remote #qctag", tag: "qctag", media: true });
  await sleep(4500);
  printAll(hidden, "sse hiding");
}
