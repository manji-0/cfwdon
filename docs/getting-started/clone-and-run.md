# Clone And Run

This guide is for someone starting from a fresh clone who wants to bring up a `cfwdon` development environment and prepare a first Cloudflare deployment.

## Repository Bootstrap
<!-- constrained-by ./development.md -->

Install Nix with flakes enabled (`experimental-features = nix-command flakes`) first. `direnv` is optional; the repository `.envrc` contains `use flake`.

1. Clone the repository and enter it.

   ```sh
   git clone https://github.com/manji-0/cfwdon.git
   cd cfwdon
   ```

2. Start the pinned toolchain shell.

   ```sh
   nix develop
   ```

3. Install the pinned `cf` and `wrangler` CLIs from the root `package.json`. Node.js comes from the dev shell, so run this inside it.

   ```sh
   npm ci
   ```

4. Run the local validation gate.

   ```sh
   just ci
   ```

   Outside the dev shell, run it as `nix develop -c just ci`.

The first `nix develop` downloads (or builds) the Rust toolchain with `wasm32-unknown-unknown`, `worker-build`, `wasm-bindgen-cli`, `just`, and related build tools. Nix does not provide `cf` or `wrangler`: the dev shell puts `node_modules/.bin` on `PATH`, so inside it `cf` and `wrangler` are the versions `npm ci` installed. Outside the shell, run them as `npx cf` and `npx wrangler`.

## Local Worker Smoke Test
<!-- constrained-by ./development.md#local-worker -->

Run the Worker locally with:

```sh
just worker-dev
```

This builds `web-ui`, applies pending local D1 migrations, and starts `cf dev` (a `--instance` or `--remote` run skips the local migration step; see [Development Workflow](development.md#local-worker)). Public, unauthenticated routes are the easiest first smoke test. Routes that need D1, R2, Auth0 tokens, or secrets require the configuration described below.

## Cloudflare Resource Template
<!-- constrained-by ../operations/cloudflare-deploy.md#provisioning-steps -->
<!-- constrained-by ../reference/configuration.md#cloudflare-bindings -->
<!-- constrained-by ../reference/configuration.md#worker-and-d1-placement -->

`cloudflare.config.ts` is the only Worker configuration: bindings, vars, cron and queue triggers, Durable Object exports, static assets, and placement. The committed file holds this instance's values. For your own instance, start from the template instead of editing from memory:

```sh
cp cloudflare.config.example.ts cloudflare.config.ts
```

Then create the required Cloudflare resources:

```sh
wrangler login
wrangler d1 create cfwdon --location=apac
wrangler r2 bucket create cfwdon-media
wrangler kv namespace create REMOTE_DNS_CACHE
wrangler kv namespace create APP_CACHE
wrangler queues create cfwdon-outbox-process
```

These `wrangler` commands do not read any config file, so they work without one. `cf` needs its own login for deploys and D1 commands: run `cf auth login`, or set `CLOUDFLARE_API_TOKEN`.

`--location=apac` places the D1 primary in Asia-Pacific (often Singapore, not Tokyo). It cannot be moved later. Check `meta.served_by_colo` on a remote query, then keep `worker.placement.region` next to that colo (`SIN` → `aws:ap-southeast-1`). Other regions: [Worker And D1 Placement](../reference/configuration.md#worker-and-d1-placement).

In `cloudflare.config.ts`, put the D1 database name and id into the `DB` binding (`bindings.d1({ name, id })`) and the KV namespace ids into `REMOTE_DNS_CACHE` and `APP_CACHE` (`bindings.kv({ id })`). Then replace the instance vars, the `bindings.text(...)` entries under `worker.env`. At minimum, set:

- `INSTANCE_DOMAIN`
- `SOURCE_URL`
- `MEDIA_PUBLIC_BASE_URL`
- `AUTH0_DOMAIN`
- `AUTH0_CLIENT_ID`
- `AUTH0_AUDIENCE`

The template also declares the `STREAM_HUB` and `RATE_LIMIT_COUNTER` Durable Objects (the `StreamHub` and `RateLimitCounter` classes in `worker.exports`, SQLite-backed and created on the first deploy), the `OUTBOX_PROCESS_QUEUE` producer and its consumer trigger for `cfwdon-outbox-process`, the `ASSETS` static assets binding, two cron triggers, and `worker.placement`. Keep these as they are. Keep `DB`, `MEDIA`, `REMOTE_DNS_CACHE`, `APP_CACHE`, and `STREAM_HUB` as the binding names unless you also update the defaults in `crates/cfwdon-core/src/config.rs`; `OUTBOX_PROCESS_QUEUE` and `ASSETS` are fixed by the Worker code.

Configure the matching Auth0 application with allowed callback URL `https://<INSTANCE_DOMAIN>/oauth/auth0/callback` and allowed logout URL `https://<INSTANCE_DOMAIN>`.

## Secrets
<!-- constrained-by ../reference/configuration.md#secret-handling -->

`ACCOUNT_PRIVATE_KEY_ENCRYPTION_KEY` protects account ActivityPub private keys; set the other secrets only for the features you enable. `wrangler` does not read `cloudflare.config.ts`, so pass the Worker name (`worker.name`) with `--name`:

```sh
wrangler secret put ACCOUNT_PRIVATE_KEY_ENCRYPTION_KEY --name cfwdon
wrangler secret put RESEND_API_KEY --name cfwdon
wrangler secret put WEB_PUSH_VAPID_PRIVATE_KEY --name cfwdon
wrangler secret put TRANSLATION_API_KEY --name cfwdon
```

Do not commit private keys, API tokens, or other secret values into documentation or templates. Auth0 domain, client ID, audience, and claim names can live in `cloudflare.config.ts`.

## Database Migrations
<!-- constrained-by ../operations/cloudflare-deploy.md#provisioning-steps -->

`just deploy` applies pending D1 migrations before it uploads the Worker. To apply them on their own, for example before the secret backfill below, pass the `DB` binding's `id` from `cloudflare.config.ts`:

```sh
cf d1 migrations apply <database-id>
```

`cf d1` commands take the database id, not the binding name `DB` or the database name. `just worker-dev` already applies pending local migrations before it starts. Run `cf d1 migrations apply <database-id> --local` yourself only when you start `cf dev` another way. Local D1 state lives in `.cloudflare/state`.

After migrating a deployed database, run the secret backfill described in [Cloudflare Deploy Checklist](../operations/cloudflare-deploy.md#provisioning-steps) if it already holds accounts or OAuth tokens.

## Deploy
<!-- constrained-by ../operations/cloudflare-deploy.md#verification-gates -->
<!-- derived-from ./development.md#wrangler-rustc-path -->

Before deploying:

```sh
just ci
```

Then deploy from inside `nix develop`:

```sh
just deploy
```

or as a one-shot with `nix develop -c just deploy`. `scripts/deploy.mjs` builds `web-ui` and `admin-ui`, applies pending D1 migrations with `cf d1 migrations apply`, then runs `cf deploy`. `just deploy --dry-run` builds and checks without touching D1 or uploading. `scripts/build_worker.mjs` checks that the `rustc` on `PATH` has `wasm32-unknown-unknown` and fails with a hint to use `nix develop` when it does not.

After deployment, verify that public instance endpoints return your configured domain, media URLs use `MEDIA_PUBLIC_BASE_URL`, protected routes accept Auth0-issued access tokens, and browser login returns through `/oauth/auth0/callback`.

## Contributor Loop
<!-- derived-from ./development.md#common-commands -->

Use these commands during normal development:

```sh
just fmt
just check
just test
just ci
```

When route behavior changes, regenerate the Mastodon compatibility docs:

```sh
python3 scripts/generate_mastodon_api_compat.py
```

## Troubleshooting
<!-- derived-from ../reference/configuration.md -->

- `just deploy --dry-run` fails with binding errors: confirm `worker.env` in `cloudflare.config.ts` has the D1 binding `DB`, the R2 binding `MEDIA`, the KV bindings `REMOTE_DNS_CACHE` and `APP_CACHE` with real ids, and the `OUTBOX_PROCESS_QUEUE` and Durable Object bindings from the template.
- `cf` or `wrangler` is not found, or `cloudflare.config.ts` cannot import `cf/config`: run `npm ci` at the repository root.
- `/app` or `/admin` shows the fallback placeholder page (Japanese text saying the assets have not been built): build the matching UI (`web-ui` or `admin-ui`) before `cf deploy`. `just deploy` builds both; `just worker-dev` rebuilds only `web-ui`.
- Protected API routes reject requests: confirm the request sends `Authorization: Bearer <Auth0 access token>`, and that `AUTH0_DOMAIN` plus `AUTH0_AUDIENCE` match the token `iss` and `aud` claims.
- Browser login does not return from Auth0: confirm the Auth0 application allows `https://<INSTANCE_DOMAIN>/oauth/auth0/callback`.
- Media URLs point at the wrong host: set `MEDIA_PUBLIC_BASE_URL` to the public R2 custom domain.
- `wasm-bindgen` version errors: the `wasm-bindgen-cli` package in `flake.nix` must match the `wasm-bindgen` version in `Cargo.lock`; re-enter `nix develop` after updating either.
- `wrangler` / `worker-build` fail with a missing `wasm32-unknown-unknown` target or `rustc is not on PATH`: you are outside the dev shell. Run `nix develop` then `just deploy`, or `nix develop -c just deploy`.

## Summary
<!-- derived-from #repository-bootstrap -->
<!-- derived-from #cloudflare-resource-template -->
<!-- derived-from #deploy -->

A fresh clone should be able to enter `nix develop`, run `npm ci` and `just ci`, copy `cloudflare.config.example.ts` to `cloudflare.config.ts`, create the D1, R2, KV, and queue resources, and deploy with `just deploy`, which also applies migrations.
