# Cloudflare Deploy Checklist

This repository is configured to run as a single Cloudflare Worker backed by D1, R2, two KV namespaces, a Queue, and a Durable Object, with Web and admin UI files attached as Workers static assets.

For local commands and CI gates, see [Development Workflow](../getting-started/development.md).
For Worker bindings, environment variables, secrets, and D1/Worker placement, see [Configuration Reference](../reference/configuration.md).

## Required Cloudflare Resources
<!-- constrained-by ../reference/configuration.md -->

- A D1 database bound as `DB`
- An R2 bucket bound as `MEDIA`
- A KV namespace bound as `REMOTE_DNS_CACHE` (remote hostname DoH validation cache)
- A KV namespace bound as `APP_CACHE` (account capability bits, public endpoint payloads, and trend lists)
- A Queue named `cfwdon-outbox-process`, bound as the producer `OUTBOX_PROCESS_QUEUE` (the same Worker is its consumer)
- A public custom domain for media objects, referenced by `MEDIA_PUBLIC_BASE_URL`

The `STREAM_HUB` Durable Object (class `StreamHub`), the `ASSETS` static assets binding, and the two cron triggers need no separate provisioning. They come from `cloudflare.config.ts` (the `StreamHub` and `RateLimitCounter` entries in `worker.exports`, `worker.assets`, and `worker.triggers`), and the Durable Object classes are created on the first `cf deploy`. `cloudflare.config.ts` is the only Worker configuration; `wrangler.config.ts` holds just the build command and assets directory. A fresh instance starts by copying `cloudflare.config.example.ts` to `cloudflare.config.ts`, then fills in the ids and values from the steps below.

## Provisioning Steps
<!-- constrained-by ../reference/configuration.md#public-instance-vars -->
<!-- constrained-by ../reference/configuration.md#worker-and-d1-placement -->

Run these steps from the repository root inside `nix develop`, after `npm ci` has installed the `cf` and `wrangler` versions pinned in the root `package.json`. Nix does not provide `wrangler`; the dev shell puts `node_modules/.bin` on `PATH`.

1. Create the D1 database in the same region you will pin the Worker to. Location is fixed at create time and cannot be changed later (see [Moving The Database](#moving-the-database)).

   ```sh
   wrangler d1 create cfwdon --location=apac
   ```

   Location hints are regional only. `apac` placed this instance's first database in Singapore (`SIN`); creating without a hint from Japan placed the next one in Osaka (`KIX`). Repeating create-without-hint landed `KIX` three times and Tokyo (`NRT`) once in four tries; the current database is that `NRT` one. Confirm with a remote query's `meta.served_by_colo`, then pair it with the nearest cloud region in `worker.placement.region` in [`cloudflare.config.ts`](../../cloudflare.config.ts) (`aws:ap-northeast-1` for `NRT`, `aws:ap-northeast-3` for `KIX`, `aws:ap-southeast-1` for `SIN`). See [Worker And D1 Placement](../reference/configuration.md#worker-and-d1-placement).

2. Create the R2 bucket.

   ```sh
   wrangler r2 bucket create cfwdon-media
   ```

3. Create the remote DNS validation KV namespace.

   ```sh
   wrangler kv namespace create REMOTE_DNS_CACHE
   ```

   Copy the returned id into the `REMOTE_DNS_CACHE` binding (`bindings.kv({ id })`) in `cloudflare.config.ts`.

4. Create the app cache KV namespace.

   ```sh
   wrangler kv namespace create APP_CACHE
   ```

   Copy the returned id into the `APP_CACHE` binding (`bindings.kv({ id })`) in `cloudflare.config.ts`.

5. Create the outbound delivery queue.

   ```sh
   wrangler queues create cfwdon-outbox-process
   ```

   The `OUTBOX_PROCESS_QUEUE` binding and the `triggers.queue` consumer in `cloudflare.config.ts` already reference this queue name.

6. Configure R2 CORS for the public instance origin.

   ```json
   {
     "rules": [
       {
         "allowed": {
           "origins": ["https://example.com"],
           "methods": ["GET"]
         }
       }
     ]
   }
   ```

   Save the policy as `r2-cors.json`, replace `https://example.com` with the `https://` origin for `INSTANCE_DOMAIN`, then apply it:

   ```sh
   npx wrangler r2 bucket cors set cfwdon-media --file r2-cors.json
   npx wrangler r2 bucket cors list cfwdon-media
   ```

   If the bucket custom domain is already serving cached objects, purge the media hostname after changing the CORS policy so cached assets pick up the new headers.

7. Copy the D1 database name and generated id into the `DB` binding (`bindings.d1({ name, id })`) in [`cloudflare.config.ts`](../../cloudflare.config.ts).

8. Replace the placeholder vars (the `bindings.text(...)` entries under `worker.env`) in [`cloudflare.config.ts`](../../cloudflare.config.ts).

   At minimum, set production values for `INSTANCE_DOMAIN`, `SOURCE_URL`, `MEDIA_PUBLIC_BASE_URL`, `AUTH0_DOMAIN`, `AUTH0_CLIENT_ID`, and `AUTH0_AUDIENCE`.

9. Configure secrets that should not be committed. `wrangler` does not read `cloudflare.config.ts`, so pass the Worker name (`worker.name`) with `--name`.

   ```sh
   wrangler secret put ACCOUNT_PRIVATE_KEY_ENCRYPTION_KEY --name cfwdon
   wrangler secret put RESEND_API_KEY --name cfwdon
   wrangler secret put WEB_PUSH_VAPID_PRIVATE_KEY --name cfwdon
   wrangler secret put TRANSLATION_API_KEY --name cfwdon
   ```

   `ACCOUNT_PRIVATE_KEY_ENCRYPTION_KEY` protects account ActivityPub private keys (see [Secret Handling](../reference/configuration.md#secret-handling)). Only set the other secrets for features you enable.

10. Apply migrations to the remote D1 database. `cf` takes the database id, which is the `DB` binding's `id` in `cloudflare.config.ts`.

   ```sh
   npx cf d1 migrations apply <database-id>
   ```

   `just deploy` (step 14) applies pending migrations on every later deploy.

11. Backfill deployed secret storage after migrations.
<!-- constrained-by ../reference/configuration.md#secret-handling -->

   Set `ACCOUNT_PRIVATE_KEY_ENCRYPTION_KEY` in the shell running the backfill to the same secret value configured in Cloudflare, then hash existing OAuth tokens and move account private keys into encrypted storage.

   ```sh
   ACCOUNT_PRIVATE_KEY_ENCRYPTION_KEY=... nix develop -c node scripts/backfill_security_secrets.mjs
   ```

   The backfill scripts target the remote database of the `DB` binding in `cloudflare.config.ts` by default. Pass `--local` for the `just worker-dev` database, or `--database-id <id>` for another database. Use `--dry-run` first if you want to inspect the generated SQL.

12. Run the full local gate.

    ```sh
    nix develop -c just ci
    ```

13. Authenticate the `cf` CLI once per machine. `cf` and the `wrangler` it delegates builds to are pinned in the root `package.json`; `just deploy` installs them with `npm ci`.

    ```sh
    npx cf auth login
    ```

    In CI or other non-interactive shells, set `CLOUDFLARE_API_TOKEN` instead.

14. Deploy the Worker.
<!-- derived-from ../getting-started/development.md#wrangler-rustc-path -->

    From `nix develop` (or run `nix develop -c just deploy`):

    ```sh
    just deploy
    ```

    `just deploy` runs `scripts/deploy.mjs`, which builds `web-ui` and `admin-ui`, applies pending D1 migrations with `cf d1 migrations apply`, and then runs `cf deploy`. Migrations go first because a new Worker may read columns they add. `just deploy --dry-run` builds and checks everything without touching D1 or uploading.

    `cf deploy` reads `cloudflare.config.ts` for bindings, triggers, and Durable Object exports, and `wrangler.config.ts` for the build command and assets directory. The build stages `web-ui/dist` into `assets/app` and `admin-ui/dist` into `assets/admin`; missing dist directories fall back to placeholder HTML. `just worker-dev`, query-count, the D1 scripts, and the D1 backup workflow read the same `cloudflare.config.ts`, so a binding change goes into that one file.

    The Worker build command checks that the `rustc` on PATH has the `wasm32-unknown-unknown` target (the Nix dev shell toolchain does) and uses `worker-build --release` (wasm-opt). Local `cf dev` (`just worker-dev`, or `WRANGLER_DEV=1`) is the only path that switches to `--dev`. Outside the dev shell the build fails early and points at `nix develop`.

    A deploy restarts Stream Hub Durable Objects and closes hibernating WebSockets.
    Clients reconnect; this is expected and is logged as
    `stream_hub_websocket` with `outcome=deploy_reset`, not as an application 5xx.

## Moving The Database
<!-- derived-from #provisioning-steps -->

D1 cannot change location, so moving means a new database and a copy. With about 12 MB this took under four minutes of downtime; the 23 MB move from `KIX` to `NRT` took about four and a half.

1. Create the new database and confirm `served_by_colo` with `SELECT 1`.
2. Add `CFWDON_MAINTENANCE: bindings.text("1")` to `worker.env` in `cloudflare.config.ts` and run `just deploy`. HTTP answers 503 with `Retry-After`, and cron and queue invocations do no D1 work, so nothing writes to the old database. Avoid the `:17` cron minute.
3. `wrangler d1 export <old-database-name> --remote --output export.sql`. `cf` has no D1 export; `wrangler` finds a remote database by its name without a config file, but not by the binding name `DB`.
4. `python3 scripts/split_d1_export.py export.sql parts/`, then run each part in order with `wrangler d1 execute <new-name> --remote --file parts/<part> --yes`. Importing the whole dump at once fails with `D1_RESET_DO`, and its row order trips foreign keys. A single row over D1's 100 KB statement limit fails its part with `SQLITE_TOOBIG`; if it is a cache row (`public_endpoint_cache`), drop that line, re-run the part with `INSERT OR IGNORE` in case it applied partially, and let the cache rebuild.
5. Compare `COUNT(*)` for every table against the dump (D1 rejects long `UNION ALL` chains; use one `SELECT` of scalar subqueries per batch of tables).
6. Point the `DB` binding's `name` and `id` and `worker.placement.region` in `cloudflare.config.ts` at the new database, remove `CFWDON_MAINTENANCE`, and run `just deploy`. It applies any migrations newer than the dump to the new database before uploading.
7. Re-enable read replication on the new database in the dashboard if it was on, and keep the old database until the move is settled.

## Stripping Metadata From Stored Media
<!-- constrained-by ../architecture/cfwdon-architecture.md#media-metadata-stripping -->

Uploads are stripped of EXIF, GPS, XMP, and video location tags before they reach R2. Objects stored by an earlier release still carry them. Migration `127_media_metadata_backfill.sql` queues every stored media attachment, avatar, header, and custom emoji, and the hourly cron rewrites them in place. No action is needed to start it.

1. Apply the migration with the deploy, as for any other migration.
2. Watch the `media_metadata_backfill` log events. The outcome is `stripped`, `unchanged`, `missing`, `unstrippable`, `unreadable`, `too_large`, `deferred`, or `abandoned`. A `deferred` object stays queued for the next run. An object is `abandoned` after 3 runs started on it without an outcome, for example because it ended the invocation.
3. Check the queue with `cf d1 query <database-id> --sql="SELECT COUNT(*) FROM media_metadata_backfill"`, using the `DB` binding's `id` from `cloudflare.config.ts`. Each hourly run handles up to 200 objects or 64 MiB. The backfill is done when the count is 0.
4. Decide what to do with each `too_large` object (over 40 MiB), each `unstrippable` object (a TIFF, which keeps its EXIF), each `unreadable` object, and each `abandoned` object. All of them still carry their metadata. Delete them, or replace them by hand.
5. Purge the media hostname from the Cloudflare cache. The `/media/:id` fallback route serves objects with `Cache-Control: public, max-age=31536000, immutable`, and the media domain caches them under its Cache Rules, so cached copies keep the old bytes until they are purged. Browsers and remote servers that already fetched a file keep their copies.

## Serving Media Safely
<!-- constrained-by ../architecture/cfwdon-architecture.md#media-content-types -->

Uploads of SVG, markup, and JPEG XL are refused, and the `/media/:id` route sends `X-Content-Type-Options: nosniff` and a `default-src 'none'` Content Security Policy. Two places still need operator action:

1. Purge `/media/*` on the instance hostname from the Cloudflare cache after deploying this change. Cached responses were stored with `Cache-Control: public, max-age=31536000, immutable` and keep their old headers until they are purged.
2. Add a Response Header Transform Rule on the `MEDIA_PUBLIC_BASE_URL` hostname. R2 serves objects there with the type stored at upload, and an earlier release could store `image/svg+xml`. Set these response headers:
   - `X-Content-Type-Options: nosniff`
   - `Content-Security-Policy: default-src 'none'; form-action 'none'`

   Then purge the media hostname from the Cloudflare cache.

Keep the media hostname separate from the instance hostname, as Mastodon does, so a file that does render never runs on the instance origin.

## Stream Hub hibernation exceptions
<!-- derived-from #provisioning-steps -->

Hibernation eviction delivers `webSocketClose` with code 1006 and reason `this Durable Object instance is no longer active`. StreamHub does not echo that close. workerd rejects codes 1004, 1005, 1006, and 1015, and a close queued onto an already-dead hibernatable socket fails in the output pump after the handler has returned `Ok`. `HibernatableWebSocketCustomEvent::run` records that rejection as `$workers.outcome=exception` with `$metadata.origin=hibernatableWebSocket`. Swallowing the synchronous `WebSocket.close` error does not stop the pump.

Handled cases log `event=stream_hub_websocket` with `handled=true`, `outcome=inactive_instance` or `deploy_reset`, and `close_reply=skipped`. SSE reconnect and the D1 poll fallback are unchanged.

If the actor IoContext is already aborted when the event is delivered, the runtime still writes `$metadata.error` before user code runs. No handler return value clears that field or rewrites `$workers.outcome`. Alert on hibernatable exceptions that do not have the handled `stream_hub_websocket` log beside them.

## Verification Gates

- `nix develop -c just ci`
- `worker.env` in `cloudflare.config.ts` has the `DB` (D1), `MEDIA` (R2), `REMOTE_DNS_CACHE` and `APP_CACHE` (KV), `OUTBOX_PROCESS_QUEUE` (Queue), `STREAM_HUB` and `RATE_LIMIT_COUNTER` (Durable Object), and `ASSETS` bindings; `worker.exports` declares `StreamHub` and `RateLimitCounter`; `worker.triggers` has both crons and the queue consumer
- production vars do not contain `replace-with-` or `example.com` placeholder values from `cloudflare.config.example.ts`
- `crates/cfwdon-core/src/config.rs` defaults match the binding names `DB`, `MEDIA`, `REMOTE_DNS_CACHE`, `APP_CACHE`, and `STREAM_HUB`
- the static assets binding in `cloudflare.config.ts` is `ASSETS: bindings.assets()`
- `crates/cfwdon-worker/src/runtime_config.rs` loads the expected instance and media environment variables
- `worker.placement.region` in `cloudflare.config.ts` matches the D1 primary colo from `served_by_colo` (this instance: `NRT` → `aws:ap-northeast-1`)
- `migrations/` contains the schema required by the Worker code

## Current Caveat

The repository is wired for Cloudflare Workers + D1 + R2 + KV + Queues + Durable Objects, but the actual D1 database ID, R2 bucket, KV namespaces, and queue are external Cloudflare resources and must exist before a real deployment can succeed.
