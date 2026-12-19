import { bindings, defineConfig, exports, triggers } from "cf/config";

// Template for cloudflare.config.ts: copy it, create the D1, R2, KV and Queue
// resources (docs/getting-started/clone-and-run.md), and fill in their ids and
// your instance values. Optional vars such as INSTANCE_EXTENDED_DESCRIPTION_HTML,
// PRIVACY_POLICY_HTML and AUTH0_ADMIN_ROLES are listed in
// docs/reference/configuration.md.

// `--mode query-count` (scripts/query_count/run.sh) swaps in the entrypoint
// that tallies D1, KV, Queue and Durable Object use per request.
export default defineConfig(({ mode }) => ({
	worker: {
		name: "cfwdon",
		compatibilityDate: "2026-04-13",
		entrypoint:
			mode === "query-count"
				? "crates/cfwdon-worker/build/query-count-entry.mjs"
				: "crates/cfwdon-worker/build/index.js",
		// Pin the Worker to the cloud region nearest the D1 primary (see
		// docs/reference/configuration.md#worker-and-d1-placement). Smart Placement
		// can chase ActivityPub origins instead of D1.
		placement: {
			region: "aws:ap-northeast-1",
		},
		observability: {
			enabled: true,
			logs: {
				enabled: true,
				headSamplingRate: 1,
			},
			traces: {
				enabled: true,
				headSamplingRate: 1,
			},
		},
		assets: {
			notFoundHandling: "none",
			runWorkerFirst: [
				"/app/login",
				"/app/logout",
				"/admin",
				"/admin/*",
				"!/admin/assets/*",
			],
		},
		triggers: [
			triggers.scheduled({
				schedule: "17 * * * *",
			}),
			triggers.scheduled({
				schedule: "17 */6 * * *",
			}),
			triggers.queue({
				maxBatchSize: 10,
				maxBatchTimeout: 0,
				maxConcurrency: 1,
				maxRetries: 3,
				name: "cfwdon-outbox-process",
			}),
		],
		env: {
			INSTANCE_DOMAIN: bindings.text("example.com"),
			INSTANCE_NAME: bindings.text("cfwdon"),
			INSTANCE_DESCRIPTION: bindings.text("Cloudflare Workers + D1 + R2 based Mastodon-compatible server"),
			SOURCE_URL: bindings.text("https://github.com/YOUR_ORG/cfwdon"),
			INSTANCE_LANGUAGES: bindings.text("en"),
			CONTACT_EMAIL: bindings.text("admin@example.com"),
			INSTANCE_THUMBNAIL_URL: bindings.text("https://media.example.com/site/thumbnail.png"),
			MEDIA_PUBLIC_BASE_URL: bindings.text("https://media.example.com"),
			EMAIL_FROM: bindings.text("cfwdon <noreply@example.com>"),
			// Protected routes validate Auth0-issued RS256 JWTs. These identifiers
			// are configuration, not secrets; keep secret Auth0 values, API keys
			// and private keys out of git (`wrangler secret put`).
			AUTH0_JWT_HEADER: bindings.text("Authorization"),
			AUTH0_DOMAIN: bindings.text("example.us.auth0.com"),
			AUTH0_CLIENT_ID: bindings.text("replace-with-auth0-application-client-id"),
			AUTH0_AUDIENCE: bindings.text("https://example.com/api"),
			AUTH0_EMAIL_CLAIM: bindings.text("email"),
			// Binding names must stay in sync with crates/cfwdon-core/src/config.rs
			// and the Worker runtime code.
			DB: bindings.d1({
				name: "cfwdon",
				id: "replace-with-d1-database-id",
			}),
			// Host-level DoH SSRF validation cache for remote ActivityPub fetches.
			REMOTE_DNS_CACHE: bindings.kv({
				id: "replace-with-remote-dns-cache-kv-namespace-id",
			}),
			// Account capability bits and other short-lived app cache entries.
			APP_CACHE: bindings.kv({
				id: "replace-with-app-cache-kv-namespace-id",
			}),
			// Served from the public custom domain in MEDIA_PUBLIC_BASE_URL, outside
			// protected API authentication; /media/:id stays a fallback.
			MEDIA: bindings.r2({
				name: "cfwdon-media",
			}),
			OUTBOX_PROCESS_QUEUE: bindings.queue({
				name: "cfwdon-outbox-process",
			}),
			STREAM_HUB: bindings.durableObject({
				worker: "cfwdon",
				exportName: "StreamHub",
			}),
			// One instance per client address, account, app token or sending server
			// (docs/reference/configuration.md#rate-limits).
			RATE_LIMIT_COUNTER: bindings.durableObject({
				worker: "cfwdon",
				exportName: "RateLimitCounter",
			}),
			ASSETS: bindings.assets(),
			// Optional Workers Analytics Engine dataset for operational data points
			// (docs/operations/runbook.md#analytics-engine-metrics). Enable Analytics
			// Engine for the account, then uncomment. Without it nothing is written.
			// METRICS: bindings.analyticsEngineDataset({ name: "cfwdon_metrics" }),
		},
		exports: {
			StreamHub: exports.durableObject({
				storage: "sqlite",
			}),
			RateLimitCounter: exports.durableObject({
				storage: "sqlite",
			}),
		},
	},
}));
