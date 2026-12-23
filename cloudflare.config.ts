import { bindings, defineConfig, exports, triggers } from "cf/config";

// The Worker configuration: `just deploy` (`cf deploy`) deploys it, and
// `just worker-dev`, query-count, the D1 scripts and the D1 backup workflow
// read the same bindings. Forks start from cloudflare.config.example.ts.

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
		// Pin the Worker next to the D1 primary (this database is APAC / NRT,
		// Tokyo). Smart Placement can chase ActivityPub origins instead of D1.
		// Confirm the colo with a remote query's `meta.served_by_colo`.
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
			INSTANCE_DOMAIN: bindings.text("fedi.manji.app"),
			INSTANCE_NAME: bindings.text("cfwdon"),
			INSTANCE_DESCRIPTION: bindings.text("Cloudflare Workers 上で動く、個人向けの Mastodon 互換サーバです。"),
			SOURCE_URL: bindings.text("https://github.com/manji-0/cfwdon"),
			INSTANCE_LANGUAGES: bindings.text("ja,en"),
			CONTACT_EMAIL: bindings.text("admin@manji.app"),
			INSTANCE_THUMBNAIL_URL: bindings.text("https://media.fedi.manji.app/site/thumbnail.png"),
			MEDIA_PUBLIC_BASE_URL: bindings.text("https://media.fedi.manji.app"),
			INSTANCE_EXTENDED_DESCRIPTION_HTML: bindings.text("<p><strong>cfwdon</strong>（fedi.manji.app）は、Cloudflare Workers / D1 / R2 上で動く個人運用の Mastodon 互換サーバです。</p>\n<p>ActivityPub で他の Fediverse サーバと連合し、WebFinger・NodeInfo・標準的な Mastodon API を通じてクライアントやリモートサーバから発見・利用できます。</p>\n<p>登録は Auth0 経由です。問い合わせは <a href=\"mailto:admin@manji.app\">admin@manji.app</a> まで。ソースコードは <a href=\"https://github.com/manji-0/cfwdon\">GitHub</a> で公開しています。</p>\n"),
			INSTANCE_EXTENDED_DESCRIPTION_UPDATED_AT: bindings.text("2026-07-23T00:00:00Z"),
			PRIVACY_POLICY_HTML: bindings.text("<p>本サーバ（fedi.manji.app / cfwdon）は個人運用の Fediverse インスタンスです。運用者は投稿・プロフィール・メディア・連合に必要なメタデータを、サービス提供のために処理します。</p>\n<p><strong>取得する情報</strong>には、アカウント識別子と認証に用いるメールアドレス、投稿本文、メディア、フォロー関係、およびアクセス・連合処理に伴う技術ログが含まれます。</p>\n<p><strong>第三者提供</strong>は、ActivityPub 連合やクライアント連携などサービス動作に必要な範囲、または法令に基づく場合に限ります。広告目的の販売は行いません。</p>\n<p><strong>保管</strong>は Cloudflare（Workers / D1 / R2 等）上で行い、運用上不要になったデータは合理的な期間内に削除または匿名化します。問い合わせは <a href=\"mailto:admin@manji.app\">admin@manji.app</a> まで。</p>\n"),
			PRIVACY_POLICY_UPDATED_AT: bindings.text("2026-07-23T00:00:00Z"),
			TERMS_OF_SERVICE_HTML: bindings.text("<p>fedi.manji.app（cfwdon）を利用することで、本利用規約に同意したものとみなします。</p>\n<p><strong>利用</strong>は個人の良識あるコミュニケーションを前提とします。違法行為、嫌がらせ、スパム、他者の権利侵害、サーバや連合先への過度な負荷、マルウェア配布などは禁止します。</p>\n<p><strong>コンテンツ</strong>の責任は投稿者にあります。運用者は規約違反や安全性上の理由で、投稿・アカウント・連合関係を制限・削除できます。本サーバはベストエフォートで提供され、無停止や完全性を保証しません。</p>\n<p>規約は予告なく更新することがあります。重要な変更がある場合はインスタンス説明などで周知します。連絡先は <a href=\"mailto:admin@manji.app\">admin@manji.app</a> です。</p>\n"),
			TERMS_OF_SERVICE_EFFECTIVE_DATE: bindings.text("2026-07-23"),
			EMAIL_FROM: bindings.text("cfwdon <noreply@fedi.manji.app>"),
			// Closed after an automated tool signed up 4,317 accounts through
			// POST /api/v1/accounts. Existing accounts are unaffected.
			REGISTRATIONS_MODE: bindings.text("none"),
			// Protected routes validate Auth0-issued RS256 JWTs. These identifiers
			// are configuration, not secrets; keep secret Auth0 values, API keys
			// and private keys out of git (`wrangler secret put`).
			AUTH0_JWT_HEADER: bindings.text("Authorization"),
			AUTH0_DOMAIN: bindings.text("auth.manji.app"),
			AUTH0_CLIENT_ID: bindings.text("6rUFgYfL4yxUBAGBogpStU4ZUfBlv9p6"),
			AUTH0_AUDIENCE: bindings.text("https://fedi.manji.app"),
			AUTH0_EMAIL_CLAIM: bindings.text("https://fedi.manji.app/claims/email"),
			AUTH0_ADMIN_ROLES: bindings.text("fedi-admin"),
			// Binding names must stay in sync with crates/cfwdon-core/src/config.rs
			// and the Worker runtime code.
			DB: bindings.d1({
				name: "cfwdon-probe-5",
				id: "4242ff57-08e1-4604-a173-ee03228c9792",
			}),
			// Host-level DoH SSRF validation cache for remote ActivityPub fetches.
			REMOTE_DNS_CACHE: bindings.kv({
				id: "c59e0ba7e3014e988aa5ab9c1f445d96",
			}),
			// Account capability bits and other short-lived app cache entries.
			APP_CACHE: bindings.kv({
				id: "aec08abb6b174e8e8b29d93fc992d9e3",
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
