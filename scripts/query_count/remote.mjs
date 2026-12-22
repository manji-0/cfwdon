// Remote posts for the scenarios, inserted as rows (entry.mjs `/__sql`).
import assert from "node:assert/strict";

const actor = "https://remote.example/users/rita";
// Remote accounts are addressed by their encoded actor URI.
export const remoteAccountId = `r_${Buffer.from(actor).toString("base64url")}`;
export const remoteUri = (name) => `${actor}/statuses/${name}`;
const text = (value) => (value == null ? "NULL" : `'${String(value).replaceAll("'", "''")}'`);

export const remoteWorld = (base) => {
  const sql = async (statements) => {
    const r = await fetch(`${base}/__sql`, { method: "POST", body: JSON.stringify(statements) });
    assert.ok(r.ok, `sql ${r.status} ${(await r.text()).slice(0, 300)}`);
  };
  return {
    // A remote author that `follower` follows.
    author: (follower) => sql([
      `INSERT INTO remote_actors (actor_uri, username, domain, inbox_uri, public_key_id, public_key_pem, display_name, profile_url) VALUES (${text(actor)}, 'rita', 'remote.example', 'https://remote.example/inbox', '${actor}#main-key', 'x', 'Rita', 'https://remote.example/@rita')`,
      `INSERT INTO follows (id, follower_account_id, target_actor_uri, state) VALUES ('follow-rita', ${text(follower)}, ${text(actor)}, 'accepted')`,
    ]),
    // `updated_at` is the time of receipt, as upsert_sql.rs writes it.
    // `mentions` is a local account id; `media` attaches one image.
    post: (name, { content = name, mentions, media, tag, replyTo, boostOf, quoteOf } = {}) => {
      const now = new Date().toISOString();
      const id = `remote-${name.replaceAll(" ", "-")}`;
      const rows = [`INSERT INTO remote_statuses (id, actor_uri, object_uri, url, in_reply_to_uri, boost_of_uri, quote_of_uri, content_html, text_content, visibility, published_at, updated_at, raw_object_json) VALUES (${text(id)}, ${text(actor)}, ${text(remoteUri(name))}, ${text(remoteUri(name))}, ${text(replyTo)}, ${text(boostOf)}, ${text(quoteOf)}, ${text(`<p>${content}</p>`)}, ${text(content)}, 'public', ${text(now)}, CURRENT_TIMESTAMP, '{}')`];
      if (mentions) rows.push(`INSERT INTO remote_status_mentions (status_id, mention_key, account_id, username, acct, url, published_at) VALUES (${text(id)}, ${text(mentions)}, ${text(mentions)}, 'qcalice', 'qcalice', 'https://localhost/@qcalice', ${text(now)})`);
      if (media) rows.push(`INSERT INTO remote_status_attachments (id, status_id, remote_url, content_type, width, height) VALUES (${text(`media-${id}`)}, ${text(id)}, 'https://remote.example/a.png', 'image/png', 4, 3)`);
      if (tag) rows.push(`INSERT INTO remote_status_hashtags (status_id, tag, actor_uri, published_at) VALUES (${text(id)}, ${text(tag)}, ${text(actor)}, ${text(now)})`);
      return sql(rows);
    },
  };
};
