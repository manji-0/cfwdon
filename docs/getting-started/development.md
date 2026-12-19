# Development Workflow

`cfwdon` pins its Rust workspace and Cloudflare Worker tooling through a Nix flake (`flake.nix` + `flake.lock`). Run commands from the repository root unless a command says otherwise.

For a fresh clone and first deploy path, see [Clone And Run](clone-and-run.md).

## Prerequisites

- Nix with flakes enabled (`experimental-features = nix-command flakes` in `nix.conf`)
- Optional: `direnv`; the repository `.envrc` contains `use flake`, so the dev shell loads on `cd`
- `npm ci` at the repository root once after cloning: it installs the `cf` and `wrangler` CLIs pinned in the root `package.json`
- Cloudflare authentication when working with Cloudflare Workers, D1, or R2: `cf auth login` (or `CLOUDFLARE_API_TOKEN`) for `cf`, and `wrangler login` for the `wrangler` commands that create resources and set secrets
- Git for repository history

The flake's `devShells.default` provides:

- Rust stable toolchain from `rust-toolchain.toml` (via `oxalica/rust-overlay`), including `rustfmt`, `clippy`, and the `wasm32-unknown-unknown` target; `flake.lock` pins the exact release (update with `nix flake update`)
- `worker-build`
- `wasm-bindgen-cli` (`wasm-bindgen-cli_0_2_129`; must match the `wasm-bindgen` version in `Cargo.lock`)
- `binaryen`
- `cargo-generate`
- `just` (task runner; recipes live in `justfile`)
- `jq`, `python3`, `pkg-config`, and `openssl`
- Node.js 24 and `pnpm` (for `web-ui`, `admin-ui`, and the `scripts/*.mjs` helpers)

Nix does not provide `cf` or `wrangler`. The shell hook puts the repository's `node_modules/.bin` on `PATH`, so inside the dev shell `cf` and `wrangler` are the versions `npm ci` installed.

Enter the shell once with `nix develop`, or run a single recipe with `nix develop -c just <recipe>`. The commands below assume you are inside the dev shell.

## Common Commands
<!-- constrained-by ../../.github/workflows/ci.yml -->

```sh
nix develop
```

```sh
just fmt
```

```sh
just fmt-check
```

```sh
just clippy
```

```sh
just check
```

```sh
just test
```

```sh
just ci
```

`just ci` runs the full local gate (web UI, server, and the `cf deploy` dry-run). Split targets are also available:

```sh
just ci-web-ui
just ci-server
just ci-deploy-dry-run
```

GitHub Actions runs `web-ui` and `server` on separate runners in parallel. The aggregate `CI / ci` job still reports overall success.

| Event | `web-ui` | `server` (`ci-server`) | `cf deploy --dry-run` |
| --- | --- | --- | --- |
| Pull request to `main` | yes | yes | no |
| Push to `main` | yes | yes | yes |
| `workflow_dispatch` | yes | yes | yes |

In GitHub Actions the `server` job installs Nix (`nixbuild/nix-quick-install-action`), restores the Nix store from the Actions cache (`nix-community/cache-nix-action`, keyed on `flake.nix`, `flake.lock`, and `rust-toolchain.toml`; only non-PR runs save or purge it), configures [nixbuild.net](../operations/nixbuild-net.md) when the `NIXBUILD_TOKEN` secret is set, loads the flake dev shell into later steps (`nicknovitski/nix-develop`), and then runs `just ci-server` and, outside pull requests, `just ci-deploy-dry-run`.

`ci-server` (PRs and `main`) is `cargo fmt --check`, native clippy `--all-targets`, wasm clippy, `cargo test --workspace`, and the Python `scripts/check_migrations.py`, `scripts/check_query_plans.py`, `scripts/check_module_layers.py`, and `scripts/check_pending_account_guard.py` checks. The GitHub `web-ui` job is `pnpm run check`, `pnpm test`, `pnpm run build`, plus `node --test scripts/lib/*.test.mjs`; the `just ci-web-ui` recipe omits that last step, so run it yourself after changing `scripts/lib/`. `cf deploy --dry-run` stays off pull requests.

Jobs do not use path filters: a skipped `web-ui` or `server` is not `success`, so the aggregator would fail. Concurrent runs cancel in-progress work for the same pull request only; `main` is not cancelled.

**Required status check:** require the aggregator **`CI / ci`** (workflow `CI`, job `ci`) in branch protection or a ruleset. This repository workflow cannot set that. Do not require a check named cf deploy dry-run; that is a step of `server`, not a job. Do not require `web-ui` and `server` separately unless skipped jobs are also treated as passing.

`just ci` currently runs:

- `ci-web-ui`: `pnpm install --frozen-lockfile`, `pnpm run check`, `pnpm test`, and `pnpm run build` in `web-ui`
- `ci-server`: `cargo fmt --all --check`, `cargo clippy` native `--all-targets` and wasm32, `cargo test --workspace`, then `scripts/check_migrations.py`, `scripts/check_query_plans.py`, `scripts/check_module_layers.py`, and `scripts/check_pending_account_guard.py` (plus its `--self-test`)
- `ci-deploy-dry-run`: `npm ci` at the repository root, then `cf deploy --dry-run` with the `cf` and `wrangler` versions pinned in the root `package.json`

`admin-ui` has no CI job or tests; `npm run check` there runs `svelte-check` if you change it.

`just check` remains a local wasm `cargo check`. CI does not run it before wasm clippy.

Use `just ci` as the minimum local gate before sending a change. GitHub PR CI does not run the deploy dry-run; run `just ci-deploy-dry-run` locally if the Worker build command, `cloudflare.config.ts`, or `wrangler.config.ts` changed.

## Worker Module Layers

`crates/cfwdon-worker` has no crate-root glob re-exports: every module imports what it uses from the module that owns it, so `use crate::…` lines are the dependency graph. Keep it that way; `scripts/check_module_layers.py` (part of `ci-server`) fails on `use crate::*` or a glob re-export in `lib.rs`.

Top-level modules fall into three layers:

- **Foundation**: infrastructure helpers (`tracked_d1`, `db_utils`, `db_session`, `observability`, `time_html`, `identity`, `runtime_config`, `response_utils`, `response_cache`, …), DTOs in `responses`, authentication (`auth`, `oauth_store`), and the `store` module, which holds repositories shared across features (`store::remote`, `store::media`, `store::relationship`, `store::local_polls`, `store::statuses`, `store::instance`).
- **Features**: `statuses`, `timelines`, `notifications`, `accounts`, `remote`, `inbox`, `delivery`, and the other route-owning modules.
- **Entry points**: `routing`, `router`, and the `#[event]` handlers in `lib.rs`.

Foundation modules must import only other foundation modules. When a feature needs a row type, a D1 query, or a pure helper that lives in another feature, move it down into `store::<feature>` or the matching foundation module instead of importing across features. The check also records the size of the largest remaining dependency cycle among top-level modules (`MAX_CYCLE_MODULES`); lower that constant when a refactor shrinks the cycle, and never raise it.

Run the check directly with:

```sh
python3 scripts/check_module_layers.py
```

## Wrangler rustc PATH
<!-- constrained-by ./clone-and-run.md#deploy -->

`cf` builds the Worker through the pinned `wrangler`, and `wrangler` and `worker-build` spawn `rustc` from `PATH`. The Rust toolchain comes from the Nix dev shell, which includes the `wasm32-unknown-unknown` target.

`scripts/build_worker.mjs` (the build command in `wrangler.config.ts`) and `just worker-dev` check that the `rustc` on `PATH` has `wasm32-unknown-unknown` and pin `RUSTC` / `CARGO` to that toolchain (`scripts/lib/wasm_rustc_env.mjs`). Outside the dev shell they fail early and tell you to use `nix develop`.

Deploy from inside `nix develop` (or a direnv-loaded shell):

```sh
just deploy
```

or as a one-shot:

```sh
nix develop -c just deploy
```

## Model Checking
<!-- constrained-by ../../crates/cfwdon-models/src/quote.rs -->

Formal models for domain protocols live in [`crates/cfwdon-models`](../../crates/cfwdon-models). The crate uses [Stateright](https://www.stateright.rs/) to explore finite state spaces and check safety (`always`) and reachability (`sometimes`) properties.

The first model covers quote approval policy and quote-state resolution in [`crates/cfwdon-domain/src/quote.rs`](../../crates/cfwdon-domain/src/quote.rs). Transition steps delegate to the same pure helpers used in production, so the checker does not duplicate business rules.

A second model covers outbound delivery retries, inbox `Accept`/`Reject` responses, and remote-follow reconciliation in [`crates/cfwdon-domain/src/delivery.rs`](../../crates/cfwdon-domain/src/delivery.rs), including the rule that terminal failure of a `Follow` activity moves a pending follow to `failed` while inbox `Reject` moves it to `rejected`.

A third model checks that two concurrently processed outbound deliveries evolve independently while each slot still follows the same retry rules as production `buffer_unordered` processing.

A fourth model covers quote approval lifecycle transitions in [`crates/cfwdon-domain/src/quote.rs`](../../crates/cfwdon-domain/src/quote.rs): local and remote publish, federation re-upsert with sticky `revoked`, and owner approve/reject/revoke paths.

A fifth model covers local follow requests and inbound remote follow requests in [`crates/cfwdon-domain/src/follow.rs`](../../crates/cfwdon-domain/src/follow.rs), including locked-account `pending` queues and authorize/reject transitions.

A sixth model covers generic outbox expansion and target delivery in [`crates/cfwdon-domain/src/delivery.rs`](../../crates/cfwdon-domain/src/delivery.rs): generic rows complete without targets or expand into per-inbox target deliveries with the same retry rules.

A seventh model covers ActivityPub audience to visibility mapping in [`crates/cfwdon-domain/src/remote/activitypub.rs`](../../crates/cfwdon-domain/src/remote/activitypub.rs), including precedence of `to` over `cc` and quote-policy restrictions on private visibility.

An eighth model covers local status composition in [`crates/cfwdon-domain/src/status/draft.rs`](../../crates/cfwdon-domain/src/status/draft.rs): `ComposingStatus` validation, quote/media/poll constraints, and `PublishIntent` quote-policy and quote-state resolution.

A ninth model covers account registration in [`crates/cfwdon-domain/src/account/registration.rs`](../../crates/cfwdon-domain/src/account/registration.rs) and [`approval.rs`](../../crates/cfwdon-domain/src/account/approval.rs): field validation, `RegistrationIntent` assignment, `LocalAccount` provisioning defaults, the `REGISTRATIONS_MODE` setting, and admin approval. It checks that only an explicit `open` setting or an admin's approval gives an account API access.

A tenth model covers inbox replay dedupe in [`crates/cfwdon-domain/src/federation/inbox.rs`](../../crates/cfwdon-domain/src/federation/inbox.rs): one activity id, a remote that retries until it gets a `2xx`, a Worker that can be cut off before or after the effect lands, and the 15-minute stale-claim reclaim. It checks that a `2xx` is only answered once the effect is applied, that an in-flight duplicate is never accepted, and that from every reachable state the activity can still be applied. A test runs the pre-fix answer (`202` for an in-flight duplicate) and expects all three checks to fail.

An eleventh model covers federation request policy in [`crates/cfwdon-domain/src/federation/`](../../crates/cfwdon-domain/src/federation/): ActivityPub signed-header requirements, actor keyId matching, static remote URL host policy, and request date skew bounds.

A twelfth model covers DNS rebinding SSRF defense in [`crates/cfwdon-domain/src/federation/dns.rs`](../../crates/cfwdon-domain/src/federation/dns.rs): hostname resolution must return only public A/AAAA addresses after static host policy passes, matching the async DNS guard in the worker.

A thirteenth model covers eight-slot outbox delivery pools in [`crates/cfwdon-domain/src/delivery.rs`](../../crates/cfwdon-domain/src/delivery.rs), matching production `buffer_unordered(8)` concurrency while checking that each slot still follows the same retry rules independently. The pool starts at the fifth-to-last attempt so the checker stays small; the refinement check covers the earlier, identical retry steps.

Quote owner approve, reject, and revoke API handlers in the worker now delegate quote-state transitions to [`OwnerQuoteAction`](../../crates/cfwdon-domain/src/quote.rs) and remote status upserts merge quote state through `merged_quote_state_for_remote_upsert`. Approve and reject also emit FEP-044f `Accept`/`Reject` QuoteRequest activities to remote quote authors, fan out `Create QuoteAuthorization` to followers, and serve dereferenceable authorization stamps under `/users/:username/statuses/:id/quote_authorizations/:key`.

Registration transitions now emit typed [`RegistrationEvent`](../../crates/cfwdon-domain/src/account/registration.rs) values through [`Transition`](../../crates/cfwdon-domain/src/transition.rs), and a fourteenth model checks that validate and provision steps surface the expected events.

Status draft transitions now emit typed [`StatusDraftEvent`](../../crates/cfwdon-domain/src/status/draft.rs) values on validate and publish-intent resolution, and a fifteenth model checks those events are surfaced consistently.

A sixteenth model covers secure mode (`AUTHORIZED_FETCH`) in [`crates/cfwdon-domain/src/federation/authorized_fetch.rs`](../../crates/cfwdon-domain/src/federation/authorized_fetch.rs). It checks that an unsigned or unverified GET never receives a non-public resource in secure mode, that an unsigned actor GET still gets the key, that a signer the owner blocks never sees the owner's posts, and that no secure-mode answer is shared-cacheable.

Refinement mappings in [`docs/reference/model-refinement.md`](../reference/model-refinement.md) link each model to domain symbols and worker call sites. Executable refinement checks cover quote policy/state resolution, status draft publish, registration, federation, delivery, follow, and ActivityPub visibility inside `verify_models()`.

```sh
cargo test -p cfwdon-models
```

`just test` and `just ci` already run `cargo test --workspace`, so model checks are part of the normal gate.

## Local Worker
<!-- constrained-by ../reference/configuration.md -->

```sh
just worker-dev
```

This rebuilds `web-ui/dist` (skip with `--skip-web-ui-build`; recipe arguments pass straight through, no `--` needed), applies pending local D1 migrations (`cf d1 migrations apply <database-id> --local`, with the id of the `DB` binding in `cloudflare.config.ts`), and starts `cf dev`. Local D1 state lives in `.cloudflare/state`. The migration step is skipped when you pass `--instance` or `--remote`. `admin-ui` is not rebuilt; build it with `(cd admin-ui && npm install && npm run build)` when you need it. The Worker build (`scripts/build_worker.mjs`) copies `web-ui/dist` to `assets/app` and `admin-ui/dist` to `assets/admin`, or fallback HTML when a dist directory is missing.

`cf dev` reads `cloudflare.config.ts` and forwards everything after `--` to the Wrangler dev server. `wrangler dev` on its own does not read `cloudflare.config.ts`, so it has no bindings; use `cf dev`.

Local `cf dev` uses `worker-build --dev` (no wasm-opt) via `WRANGLER_DEV=1` / `WORKER_BUILD_PROFILE=dev`. `just deploy` and CI `cf deploy --dry-run` stay on `worker-build --release`. Force a release wasm under `just worker-dev` with `WORKER_BUILD_PROFILE=release`. Bare `cf dev` (not `just worker-dev`) needs the same env. Wrangler dev flags such as `--remote` or `--var NAME:value` go after `--`:

```sh
WRANGLER_DEV=1 cf dev
```

### Connect to a specific instance

```sh
# Local worker code + local D1, but Mastodon instance metadata uses this domain.
just worker-dev --instance fedi.manji.app

# Local worker code against remote Cloudflare bindings (D1/KV/R2) for that deployment.
just worker-dev --instance fedi.manji.app --remote
```

`--instance` accepts a bare domain (`fedi.manji.app`) or full URL (`https://fedi.manji.app`).
It overrides `INSTANCE_DOMAIN` and the matching Auth0 audience/email-claim vars for the dev process.

### Web UI hot reload against an instance

```sh
# Proxy API/auth routes to the local worker on :8787 (run `just worker-dev` in another terminal).
just web-ui-dev

# Proxy API/auth routes to a remote instance (read-only/public flows; Auth0 callback stays remote).
just web-ui-dev --instance https://fedi.manji.app
```

`just web-ui-dev` runs Vite on port `5173` with `/app/` hot reload. API routes under `/api`, `/oauth`, `/app/login`, and `/app/logout` are proxied to the configured origin.

### Auth0 on localhost

Local login sends Auth0 a callback URL such as `http://127.0.0.1:8787/oauth/auth0/callback`.
Add the following to the Auth0 application (same app as production, or a separate dev app via `.dev.vars`):

| Auth0 setting | Local values |
| --- | --- |
| Allowed Callback URLs | `http://127.0.0.1:8787/oauth/auth0/callback`, `http://localhost:8787/oauth/auth0/callback` |
| Allowed Logout URLs | `http://127.0.0.1:8787`, `http://localhost:8787` |
| Allowed Web Origins / CORS | same as logout URLs |

When using `just web-ui-dev` against the local worker, also allow port `5173` with the same paths.

`just worker-dev` (without `--instance` or `--remote`) and `just web-ui-dev` against a local origin print this checklist on startup. See also [Auth0 Configuration Guide](../operations/auth0-configuration.md#local-development).

Routes that require D1, R2, or secrets need local or remote bindings configured according to the [Configuration Reference](../reference/configuration.md) and [Cloudflare Deploy Checklist](../operations/cloudflare-deploy.md).

## Mastodon API Compatibility Docs
<!-- derived-from ../mastodon-api-compat/README.md -->

Regenerate the compatibility inventory with:

```sh
python3 scripts/generate_mastodon_api_compat.py
```

Generated files live under `docs/mastodon-api-compat/`. Regenerate them whenever routes are added, removed, or intentionally diverge from Mastodon behavior, then review:

- `docs/mastodon-api-compat/README.md`
- `docs/mastodon-api-compat/inventory.md`
- `docs/mastodon-api-compat/todo-unimplemented.md`
- `docs/mastodon-api-compat/todo-compat.md`

## Git Notes

Use conventional commit messages, for example:

```sh
git commit -m "docs: update project documentation"
```

Before pushing, check the final diff:

```sh
git status --short
git diff --stat HEAD
```
