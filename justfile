# Task runner for cfwdon. Run inside the Nix dev shell:
#   nix develop -c just <recipe>
# or enter it once with `nix develop` (or direnv `use flake`).

default:
    @just --list

fmt:
    cargo fmt --all

fmt-check:
    cargo fmt --all --check

check:
    cargo check --workspace --target wasm32-unknown-unknown

clippy:
    cargo clippy --workspace --all-targets -- -D warnings
    cargo clippy --workspace --target wasm32-unknown-unknown -- -D warnings

test:
    cargo test --workspace

ci-web-ui:
    cd web-ui && pnpm install --frozen-lockfile && pnpm run check && pnpm test && pnpm run build

ci-server: fmt-check clippy test
    python3 scripts/check_migrations.py
    python3 scripts/check_query_plans.py
    python3 scripts/check_module_layers.py
    python3 scripts/check_pending_account_guard.py
    python3 scripts/check_pending_account_guard.py --self-test

# Build the Worker with the cf CLI and check it without uploading.
ci-deploy-dry-run:
    npm ci --no-audit --no-fund
    CF_QUIET=1 npx cf deploy --dry-run

ci: ci-web-ui ci-server ci-deploy-dry-run

# Production deploy: UI bundles, pending D1 migrations, then `cf deploy`.
# Needs `cf auth login` (or CLOUDFLARE_API_TOKEN). `--dry-run` skips D1 and upload.
deploy *args:
    node scripts/deploy.mjs {{args}}

worker-dev *args:
    node scripts/run_worker_dev.mjs {{args}}

web-ui-dev *args:
    node scripts/run_web_ui_dev.mjs {{args}}

# Approve a pending account by username or e-mail, e.g. the first admin:
#   just approve-account --remote alice
approve-account *args:
    node scripts/approve_account.mjs {{args}}

# Cheapest schema and SQL for the hottest D1 queries, by exhaustive search.
# Name groups of scripts/query_search/workload.mjs to run only those.
query-search *args:
    node scripts/query_search/search.mjs {{args}}

# D1 statements and serial rounds per API request on a seeded local DB
# (build the worker first); see scripts/query_count/run.sh.
query-count *args:
    bash scripts/query_count/run.sh {{args}}
