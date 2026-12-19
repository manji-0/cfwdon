# cfwdon

`cfwdon` is a Mastodon-compatible server for Cloudflare Workers. It is written in Rust and uses Cloudflare D1 for relational state, R2 for media storage, KV for short-lived caches, Queues for outbound delivery, a Durable Object for streaming fan-out, and Auth0 as the authentication boundary for protected API routes.

The project is still early software. The current focus is making the Mastodon API surface, ActivityPub federation behavior, and Cloudflare deployment story explicit enough that contributors can work on compatibility without first reverse-engineering the whole Worker.

## Status

- Rust workspace with `cfwdon-core`, `cfwdon-domain`, `cfwdon-models`, and `cfwdon-worker`
- Cloudflare Worker deployment through the `cf` CLI (`just deploy`)
- D1 migrations plus R2, KV, Queue, and Durable Object (`StreamHub`) bindings
- Web UI (`web-ui/`, React) at `/app` and admin UI (`admin-ui/`, Svelte) at `/admin`, served as Workers static assets
- Mastodon API compatibility inventory generated from upstream routes
- ActivityPub actor, inbox, outbox, delivery, follow, status, poll, and interaction slices
- Optional misc Workers under [`workers/`](workers/) (Auth0 email helper, ActivityPub→X mirror)

For the detailed route inventory, see [Mastodon API Compatibility](docs/mastodon-api-compat/README.md).

## Formal Verification
<!-- derived-from ./docs/reference/model-refinement.md -->
<!-- constrained-by ./docs/getting-started/development.md#model-checking -->

`cfwdon` keeps finite-state models in [`crates/cfwdon-models`](crates/cfwdon-models) and checks them with [Stateright](https://www.stateright.rs/). Transition steps call the same pure helpers in [`crates/cfwdon-domain`](crates/cfwdon-domain) that production code uses, so the checker does not duplicate business rules.

| Area | Status |
| --- | --- |
| Stateright models | **16** models covering quote policy, quote approval, registration and its approval, status drafts, inbox replay, outbound delivery, follow requests, ActivityPub visibility, secure mode (authorized fetch), and federation request/DNS policy |
| Refinement mapping | **16 / 16** executable checks link model actions to worker handlers and domain steps |
| CI gate | `just ci` runs `cargo test --workspace`, which includes `verify_models()` |

`verify_models()` runs Stateright `always` / `sometimes` property checks and `refinement::verify_refinements()`. Refinement treats the worker as a restricted implementation: handlers may refuse transitions the model still explores, but allowed steps must match domain effects.

```sh
cargo test -p cfwdon-models
```

For the full catalog and worked examples, see [Model Refinement Mapping](docs/reference/model-refinement.md). For contributor workflow notes, see [Model Checking](docs/getting-started/development.md#model-checking).

## Requirements

- [Nix](https://nixos.org/download/) with flakes enabled (`experimental-features = nix-command flakes`)
- Cloudflare account access for Workers, D1, R2, KV, and Queues operations
- `cf` authentication (`npx cf auth login`) for deploys, and `wrangler` authentication for remote resource changes

The development shell installs the Rust toolchain, `wasm32-unknown-unknown`, `worker-build`, `wasm-bindgen-cli`, `binaryen`, Node.js, `pnpm`, and supporting tools declared in [flake.nix](flake.nix). The `cf` and `wrangler` CLIs are pinned in the root [package.json](package.json): run `npm ci` once after cloning, and the shell puts them on `PATH`. The Worker configuration is [cloudflare.config.ts](cloudflare.config.ts); a new instance starts from [cloudflare.config.example.ts](cloudflare.config.example.ts). Tasks are [just](https://just.systems/) recipes in the [justfile](justfile).

## Quick Start
<!-- derived-from ./docs/getting-started/clone-and-run.md -->

```sh
nix develop
npm ci
just ci
```

To run the Worker locally:

```sh
just worker-dev
```

Local routes that depend on D1, R2, or Auth0 need matching local or remote bindings. Start with [Clone And Run](docs/getting-started/clone-and-run.md), then use [Development Workflow](docs/getting-started/development.md) for the day-to-day loop and [Configuration Reference](docs/reference/configuration.md) for runtime values.

## Documentation
<!-- derived-from ./docs/README.md -->

- [Documentation Index](docs/README.md)
- [Clone And Run](docs/getting-started/clone-and-run.md)
- [Development Workflow](docs/getting-started/development.md)
- [Configuration Reference](docs/reference/configuration.md)
- [Cloudflare Deploy Checklist](docs/operations/cloudflare-deploy.md)
- [Operations Runbook](docs/operations/runbook.md)
- [Launch Checklist](docs/operations/launch-checklist.md)
- [Auth0 Configuration Guide](docs/operations/auth0-configuration.md)
- [Cloudflare Access Configuration Guide](docs/operations/cloudflare-access-configuration.md)
- [Architecture](docs/architecture/cfwdon-architecture.md)
- [Model Refinement Mapping](docs/reference/model-refinement.md)
- [Project TODO](docs/planning/full-todo.md)
- [Mastodon API Compatibility](docs/mastodon-api-compat/README.md)

## Compatibility Docs
<!-- derived-from ./docs/mastodon-api-compat/README.md -->

The Mastodon API compatibility files are generated from upstream Mastodon routes and the local Worker router:

```sh
python3 scripts/generate_mastodon_api_compat.py
```

Regenerate them when route handlers are added, removed, or intentionally diverge from Mastodon behavior.

## Contributing
<!-- constrained-by ./docs/getting-started/development.md -->

Before opening a change, run:

```sh
nix develop -c just ci
```

Use conventional commit messages for commits. For documentation changes, keep hand-written docs under `docs/getting-started`, `docs/reference`, `docs/operations`, `docs/architecture`, or `docs/planning`; keep generated compatibility output under `docs/mastodon-api-compat`.

## License

AGPL-3.0-or-later.
