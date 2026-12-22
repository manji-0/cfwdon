use crate::db_utils::d1_results;
use crate::deferred::defer;
use crate::federation::fetch_remote_http_prefix;
use crate::id_utils::generate_entity_id;
use crate::media::{find_remote_status_attachments_by_status_id, image_dimensions};
use crate::remote::{
    dispatch_remote_status_notifications, find_remote_status_by_id,
    find_remote_status_by_url_or_object_uri, resolve_remote_status_by_url,
};
use crate::statuses::{
    build_remote_status_card_value, build_status_card_value, enrich_card_with_remote_preview,
    find_local_status_by_object_uri, find_status_by_id,
};
use crate::time_html::{add_seconds_to_iso_string, now_iso_string};
use crate::tracked_d1::{D1Database, D1PreparedStatement};
use cfwdon_core::AppConfig;
use serde::Deserialize;
use worker::{Env, Error, Result, console_error, d1::D1Type};

pub(crate) const JOB_CARD_UNFURL: &str = "card_unfurl";
pub(crate) const JOB_RESOLVE_IN_REPLY_TO: &str = "resolve_in_reply_to";
pub(crate) const JOB_REMOTE_CONTEXT_FETCH: &str = "remote_context_fetch";
pub(crate) const JOB_REMOTE_STATUS_NOTIFY: &str = "remote_status_notify";
pub(crate) const JOB_REMOTE_MEDIA_DIMENSIONS: &str = "remote_media_dimensions";

const MAX_ATTEMPTS: i32 = 5;
const BASE_BACKOFF_SECS: i64 = 60;
pub(crate) const BACKGROUND_JOB_STALE_MODIFIER: &str = "-15 minutes";
const STALE_RECLAIM_ERROR: &str =
    "reclaimed after stale running state (worker cancellation or timeout)";

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BackgroundJobReclaimReport {
    pub requeued: u32,
    pub failed: u32,
}

// `idx_background_jobs_live` leaves completed jobs out, so they cost no index
// writes. SQLite uses a partial index only when the query repeats its condition:
// keep `status IN ('pending', 'running', 'failed')` in every lookup here, next to
// the narrower status it needs.

/// Soft-enqueue: if a pending job for the same type+payload already exists,
/// skip insertion to avoid duplicate work. One statement checks and inserts.
pub(crate) async fn soft_enqueue_background_job(
    db: &D1Database,
    job_type: &str,
    payload_json: &str,
    next_run_at: &str,
) -> Result<()> {
    background_job_statement(db, job_type, payload_json, next_run_at)?
        .run()
        .await?;
    Ok(())
}

/// Queues a job unless the same one is already waiting or running.
pub(crate) fn background_job_statement(
    db: &D1Database,
    job_type: &str,
    payload_json: &str,
    next_run_at: &str,
) -> Result<D1PreparedStatement> {
    let id = generate_entity_id(16)?;
    let now = now_iso_string()?;
    let bindings = [
        D1Type::Text(&id),
        D1Type::Text(job_type),
        D1Type::Text(payload_json),
        D1Type::Text(next_run_at),
        D1Type::Text(&now),
    ];
    db.prepare(
        "INSERT OR IGNORE INTO background_jobs
         (id, job_type, payload_json, status, attempts, next_run_at, created_at, updated_at)
         SELECT ?1, ?2, ?3, 'pending', 0, ?4, ?5, ?5
         WHERE NOT EXISTS (
             SELECT 1
             FROM background_jobs
             WHERE job_type = ?2
               AND payload_json = ?3
               AND status IN ('pending', 'running', 'failed')
               AND status IN ('pending', 'running')
         )",
    )
    .bind_refs(bindings.iter())
}

#[derive(Deserialize)]
struct BackgroundJobRow {
    id: String,
    job_type: String,
    payload_json: String,
    attempts: i32,
}

/// Reset `running` jobs left behind when the Workers runtime cancels an
/// invocation (no completion/retry write). Mirrors inbox/outbox stale reclaim.
pub(crate) async fn reclaim_stale_background_jobs(
    db: &D1Database,
    limit: u32,
) -> Result<BackgroundJobReclaimReport> {
    let limit = i32::try_from(limit).unwrap_or(100);
    let now = now_iso_string()?;
    let stale_modifier = BACKGROUND_JOB_STALE_MODIFIER;
    let last_error = STALE_RECLAIM_ERROR;

    let fail_bindings = [
        D1Type::Text(&now),
        D1Type::Text(last_error),
        D1Type::Text(stale_modifier),
        D1Type::Integer(MAX_ATTEMPTS),
        D1Type::Integer(limit),
    ];
    let failed = db
        .prepare(
            "UPDATE background_jobs
             SET status = 'failed',
                 attempts = attempts + 1,
                 next_run_at = ?1,
                 last_error = ?2,
                 updated_at = ?1
             WHERE id IN (
               SELECT id
               FROM background_jobs
               WHERE status IN ('pending', 'running', 'failed')
                 AND status = 'running'
                 AND datetime(replace(replace(updated_at, 'T', ' '), 'Z', ''))
                     <= datetime(CURRENT_TIMESTAMP, ?3)
                 AND attempts + 1 >= ?4
               ORDER BY updated_at ASC
               LIMIT ?5
             )",
        )
        .bind_refs(fail_bindings.iter())?
        .run()
        .await?;
    let failed_count = failed.meta()?.and_then(|meta| meta.changes).unwrap_or(0) as u32;

    let remaining = limit.saturating_sub(i32::try_from(failed_count).unwrap_or(i32::MAX));
    if remaining <= 0 {
        return Ok(BackgroundJobReclaimReport {
            requeued: 0,
            failed: failed_count,
        });
    }

    let requeue_bindings = [
        D1Type::Text(&now),
        D1Type::Text(last_error),
        D1Type::Text(stale_modifier),
        D1Type::Integer(MAX_ATTEMPTS),
        D1Type::Integer(remaining),
    ];
    let requeued = db
        .prepare(
            "UPDATE background_jobs
             SET status = 'pending',
                 attempts = attempts + 1,
                 next_run_at = ?1,
                 last_error = ?2,
                 updated_at = ?1
             WHERE id IN (
               SELECT id
               FROM background_jobs
               WHERE status IN ('pending', 'running', 'failed')
                 AND status = 'running'
                 AND datetime(replace(replace(updated_at, 'T', ' '), 'Z', ''))
                     <= datetime(CURRENT_TIMESTAMP, ?3)
                 AND attempts + 1 < ?4
               ORDER BY updated_at ASC
               LIMIT ?5
             )",
        )
        .bind_refs(requeue_bindings.iter())?
        .run()
        .await?;

    Ok(BackgroundJobReclaimReport {
        requeued: requeued.meta()?.and_then(|meta| meta.changes).unwrap_or(0) as u32,
        failed: failed_count,
    })
}

pub(crate) async fn process_due_background_jobs(
    db: &D1Database,
    config: &AppConfig,
    env: Option<&Env>,
    limit: u32,
) -> Result<u32> {
    let now = now_iso_string()?;
    let limit_val = i32::try_from(limit).unwrap_or(i32::MAX);

    // Claim pending jobs in one statement so a concurrent immediate run
    // (`run_pending_background_job_now`) cannot take the same row.
    let claim_bindings = [D1Type::Text(&now), D1Type::Integer(limit_val)];
    let claimed = db
        .prepare(
            "UPDATE background_jobs
             SET status = 'running', updated_at = ?1
             WHERE id IN (
                 SELECT id
                 FROM background_jobs
                 WHERE status IN ('pending', 'running', 'failed')
                   AND status = 'pending'
                   AND next_run_at <= ?1
                 ORDER BY next_run_at ASC
                 LIMIT ?2
             )
               AND status = 'pending'
             RETURNING id, job_type, payload_json, attempts",
        )
        .bind_refs(claim_bindings.iter())?
        .all()
        .await?;

    let jobs = d1_results::<BackgroundJobRow>(&claimed)?;
    if jobs.is_empty() {
        return Ok(0);
    }

    let mut processed = 0u32;
    for job in jobs {
        if run_claimed_background_job(db, config, env, &job, &now).await? {
            processed += 1;
        }
    }

    Ok(processed)
}

/// Run one job already marked `running` and record its outcome: `completed`
/// on success, otherwise a backoff retry or `failed` at [`MAX_ATTEMPTS`].
/// Returns whether the job succeeded.
async fn run_claimed_background_job(
    db: &D1Database,
    config: &AppConfig,
    env: Option<&Env>,
    job: &BackgroundJobRow,
    now: &str,
) -> Result<bool> {
    let now = now.to_owned();
    let result = handle_job(db, config, env, &job.job_type, &job.payload_json).await;
    let succeeded = result.is_ok();
    match result {
        Ok(()) => {
            let finish_bindings = [D1Type::Text(&job.id), D1Type::Text(&now)];
            let _ = db
                .prepare(
                    "UPDATE background_jobs
                     SET status = 'completed', updated_at = ?2
                     WHERE id = ?1",
                )
                .bind_refs(finish_bindings.iter())?
                .run()
                .await;
        }
        Err(err) => {
            let next_attempts = job.attempts + 1;
            let (new_status, next_run_at) = if next_attempts >= MAX_ATTEMPTS {
                ("failed".to_owned(), now.clone())
            } else {
                let backoff_secs = BASE_BACKOFF_SECS * (1i64 << next_attempts.min(6));
                let backoff_secs_u64 =
                    u64::try_from(backoff_secs).unwrap_or(BASE_BACKOFF_SECS as u64);
                let next = add_seconds_to_iso_string(&now, backoff_secs_u64).unwrap_or(now.clone());
                ("pending".to_owned(), next)
            };
            let error_msg = err.to_string();
            let retry_bindings = [
                D1Type::Text(&new_status),
                D1Type::Integer(next_attempts),
                D1Type::Text(&next_run_at),
                D1Type::Text(&error_msg),
                D1Type::Text(&now),
                D1Type::Text(&job.id),
            ];
            let _ = db
                .prepare(
                    "UPDATE background_jobs
                     SET status = ?1,
                         attempts = ?2,
                         next_run_at = ?3,
                         last_error = ?4,
                         updated_at = ?5
                     WHERE id = ?6",
                )
                .bind_refs(retry_bindings.iter())?
                .run()
                .await;
        }
    }
    Ok(succeeded)
}

/// [`soft_enqueue_background_job`] due now, then run that job after the
/// response instead of waiting for the hourly cron. The job row stays the
/// fallback: if the deferred run is cancelled or fails, cron retries it.
pub(crate) async fn enqueue_and_run_background_job_soon(
    db: &D1Database,
    config: &AppConfig,
    env: &Env,
    job_type: &str,
    payload_json: &str,
) -> Result<()> {
    soft_enqueue_background_job(db, job_type, payload_json, &now_iso_string()?).await?;
    let db = db.detached();
    let config = config.clone();
    let env = env.clone();
    let job_type = job_type.to_owned();
    let payload_json = payload_json.to_owned();
    defer(async move {
        if let Err(error) =
            run_pending_background_job_now(&db, &config, &env, &job_type, &payload_json).await
        {
            console_error!("immediate background job run failed ({job_type}): {error}");
        }
    });
    Ok(())
}

/// Claim the pending job for `job_type` + `payload_json` and run it. The claim
/// is one conditional UPDATE, so a cron batch that already took the row (or a
/// concurrent run) leaves nothing to claim here.
async fn run_pending_background_job_now(
    db: &D1Database,
    config: &AppConfig,
    env: &Env,
    job_type: &str,
    payload_json: &str,
) -> Result<()> {
    let now = now_iso_string()?;
    let bindings = [
        D1Type::Text(job_type),
        D1Type::Text(payload_json),
        D1Type::Text(&now),
    ];
    let claimed = db
        .prepare(
            "UPDATE background_jobs
             SET status = 'running', updated_at = ?3
             WHERE id = (
                 SELECT id
                 FROM background_jobs
                 WHERE job_type = ?1
                   AND payload_json = ?2
                   AND status IN ('pending', 'running', 'failed')
                   AND status = 'pending'
                   AND next_run_at <= ?3
                 ORDER BY next_run_at ASC
                 LIMIT 1
             )
               AND status = 'pending'
             RETURNING id, job_type, payload_json, attempts",
        )
        .bind_refs(bindings.iter())?
        .all()
        .await?;
    for job in d1_results::<BackgroundJobRow>(&claimed)? {
        run_claimed_background_job(db, config, Some(env), &job, &now).await?;
    }
    Ok(())
}

async fn handle_job(
    db: &D1Database,
    config: &AppConfig,
    env: Option<&Env>,
    job_type: &str,
    payload_json: &str,
) -> Result<()> {
    match job_type {
        JOB_CARD_UNFURL => handle_card_unfurl(db, payload_json).await,
        JOB_RESOLVE_IN_REPLY_TO => handle_resolve_in_reply_to(db, config, payload_json).await,
        JOB_REMOTE_CONTEXT_FETCH => {
            handle_remote_context_fetch(db, config, env, payload_json).await
        }
        JOB_REMOTE_STATUS_NOTIFY => {
            handle_remote_status_notify(db, config, env, payload_json).await
        }
        JOB_REMOTE_MEDIA_DIMENSIONS => handle_remote_media_dimensions(db, payload_json).await,
        other => Err(Error::RustError(format!("unknown job type: {other}"))),
    }
}

// ─── card_unfurl ─────────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct CardUnfurlPayload {
    status_kind: String,
    status_id: String,
}

async fn handle_card_unfurl(db: &D1Database, payload_json: &str) -> Result<()> {
    let payload: CardUnfurlPayload = serde_json::from_str(payload_json)
        .map_err(|e| Error::RustError(format!("invalid card_unfurl payload: {e}")))?;

    match payload.status_kind.as_str() {
        "local" => {
            let Some(status) = find_status_by_id(db, &payload.status_id).await? else {
                return Ok(());
            };
            let Some(mut card) = build_status_card_value(&status.text) else {
                return Ok(());
            };
            enrich_card_with_remote_preview(&mut card).await?;
            let card_json =
                serde_json::to_string(&card).map_err(|e| Error::RustError(e.to_string()))?;
            let bindings = [D1Type::Text(&card_json), D1Type::Text(&status.id)];
            db.prepare(
                "UPDATE statuses SET card_json = ?1, updated_at = CURRENT_TIMESTAMP WHERE id = ?2",
            )
            .bind_refs(bindings.iter())?
            .run()
            .await?;
        }
        "remote" => {
            let Some(status) = find_remote_status_by_id(db, &payload.status_id).await? else {
                return Ok(());
            };
            let attachments = find_remote_status_attachments_by_status_id(db, &status.id).await?;
            let text = status.plain_text();
            let Some(mut card) = build_remote_status_card_value(&text, &attachments) else {
                return Ok(());
            };
            enrich_card_with_remote_preview(&mut card).await?;
            let card_json =
                serde_json::to_string(&card).map_err(|e| Error::RustError(e.to_string()))?;
            let bindings = [D1Type::Text(&card_json), D1Type::Text(&status.id)];
            db.prepare("UPDATE remote_statuses SET card_json = ?1, updated_at = CURRENT_TIMESTAMP WHERE id = ?2")
                .bind_refs(bindings.iter())?
                .run()
                .await?;
        }
        other => {
            return Err(Error::RustError(format!(
                "invalid status_kind in card_unfurl: {other}"
            )));
        }
    }
    Ok(())
}

// ─── resolve_in_reply_to ─────────────────────────────────────────────────────

#[derive(Deserialize)]
struct ResolveInReplyToPayload {
    remote_status_id: String,
}

async fn handle_resolve_in_reply_to(
    db: &D1Database,
    config: &AppConfig,
    payload_json: &str,
) -> Result<()> {
    let payload: ResolveInReplyToPayload = serde_json::from_str(payload_json)
        .map_err(|e| Error::RustError(format!("invalid resolve_in_reply_to payload: {e}")))?;

    let Some(status) = find_remote_status_by_id(db, &payload.remote_status_id).await? else {
        return Ok(());
    };
    if status.in_reply_to_id.is_some() {
        return Ok(());
    }
    let Some(ref uri) = status.in_reply_to_uri else {
        return Ok(());
    };

    let resolved_id = if let Some(remote) = find_remote_status_by_url_or_object_uri(db, uri).await?
    {
        Some(remote.id)
    } else if let Some(local) = find_local_status_by_object_uri(db, config, uri).await? {
        Some(local.id)
    } else {
        None
    };

    if let Some(id) = resolved_id {
        let bindings = [D1Type::Text(&id), D1Type::Text(&payload.remote_status_id)];
        db.prepare(
            "UPDATE remote_statuses
             SET in_reply_to_id = ?1, updated_at = CURRENT_TIMESTAMP
             WHERE id = ?2",
        )
        .bind_refs(bindings.iter())?
        .run()
        .await?;
    }
    Ok(())
}

// ─── remote_context_fetch ────────────────────────────────────────────────────

#[derive(Deserialize)]
struct RemoteContextFetchPayload {
    uri: String,
}

async fn handle_remote_context_fetch(
    db: &D1Database,
    config: &AppConfig,
    _env: Option<&Env>,
    payload_json: &str,
) -> Result<()> {
    let payload: RemoteContextFetchPayload = serde_json::from_str(payload_json)
        .map_err(|e| Error::RustError(format!("invalid remote_context_fetch payload: {e}")))?;

    // Skip if we already have it.
    if find_remote_status_by_url_or_object_uri(db, &payload.uri)
        .await?
        .is_some()
    {
        return Ok(());
    }

    // Signed resolve path (authorized_fetch), signed as the instance actor.
    // Propagate fetch errors into job last_error for operability.
    match resolve_remote_status_by_url(db, config, &payload.uri).await {
        Ok(Some(_)) => Ok(()),
        Ok(None) => Err(Error::RustError(format!(
            "remote_context_fetch unresolved: {}",
            payload.uri
        ))),
        Err(error) => Err(error),
    }
}

// ─── remote_status_notify ────────────────────────────────────────────────────

#[derive(Deserialize)]
struct RemoteStatusNotifyPayload {
    status_id: String,
    actor_uri: String,
    kind: String,
}

async fn handle_remote_status_notify(
    db: &D1Database,
    config: &AppConfig,
    env: Option<&Env>,
    payload_json: &str,
) -> Result<()> {
    let payload: RemoteStatusNotifyPayload =
        serde_json::from_str(payload_json).map_err(|error| {
            Error::RustError(format!("invalid remote_status_notify payload: {error}"))
        })?;
    dispatch_remote_status_notifications(
        env,
        db,
        config,
        &payload.status_id,
        &payload.actor_uri,
        &payload.kind,
    )
    .await
}

// ─── remote_media_dimensions ─────────────────────────────────────────────────

/// Enough of a JPEG, PNG, GIF or WebP file to reach its size header.
const IMAGE_HEADER_PREFIX_BYTES: usize = 128 * 1024;

#[derive(Deserialize)]
struct RemoteMediaDimensionsPayload {
    status_id: String,
}

/// Fill width and height of remote images the origin sent without them, from
/// the file header. A file whose header does not parse is left as it is:
/// retrying cannot help. Fetch failures are retried by failing the job after
/// the other attachments are done; filled rows are skipped on the retry.
async fn handle_remote_media_dimensions(db: &D1Database, payload_json: &str) -> Result<()> {
    let payload: RemoteMediaDimensionsPayload =
        serde_json::from_str(payload_json).map_err(|error| {
            Error::RustError(format!("invalid remote_media_dimensions payload: {error}"))
        })?;
    let attachments = find_remote_status_attachments_by_status_id(db, &payload.status_id).await?;
    let mut failures = Vec::new();
    for attachment in attachments.iter().filter(|row| row.needs_dimensions()) {
        let prefix =
            match fetch_remote_http_prefix(&attachment.remote_url, IMAGE_HEADER_PREFIX_BYTES).await
            {
                Ok(prefix) => prefix,
                Err(error) => {
                    failures.push(format!("{}: {error}", attachment.remote_url));
                    continue;
                }
            };
        let Some((width, height)) = image_dimensions(&attachment.content_type, &prefix) else {
            continue;
        };
        let bindings = [
            D1Type::Integer(width as i32),
            D1Type::Integer(height as i32),
            D1Type::Text(&attachment.id),
        ];
        db.prepare(
            "UPDATE remote_status_attachments SET width = ?1, height = ?2
             WHERE id = ?3 AND (width IS NULL OR height IS NULL)",
        )
        .bind_refs(bindings.iter())?
        .run()
        .await?;
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(Error::RustError(format!(
            "failed to read remote image dimensions: {}",
            failures.join("; ")
        )))
    }
}

// ─── Payload helpers used from call sites ────────────────────────────────────

pub(crate) fn card_unfurl_payload(status_kind: &str, status_id: &str) -> String {
    serde_json::json!({
        "status_kind": status_kind,
        "status_id": status_id,
    })
    .to_string()
}

pub(crate) fn resolve_in_reply_to_payload(remote_status_id: &str) -> String {
    serde_json::json!({ "remote_status_id": remote_status_id }).to_string()
}

pub(crate) fn remote_media_dimensions_payload(status_id: &str) -> String {
    serde_json::json!({ "status_id": status_id }).to_string()
}

pub(crate) fn remote_context_fetch_payload(uri: &str) -> String {
    serde_json::json!({ "uri": uri }).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_job_reclaim_report_defaults_to_zero() {
        let report = BackgroundJobReclaimReport::default();
        assert_eq!(report.requeued, 0);
        assert_eq!(report.failed, 0);
    }

    #[test]
    fn remote_media_dimensions_payload_round_trips_the_status_id() {
        let payload = remote_media_dimensions_payload("status-1");
        let parsed: RemoteMediaDimensionsPayload = serde_json::from_str(&payload).unwrap();
        assert_eq!(parsed.status_id, "status-1");
    }

    #[test]
    fn background_job_stale_modifier_matches_inbox_window() {
        assert_eq!(BACKGROUND_JOB_STALE_MODIFIER, "-15 minutes");
    }

    #[test]
    fn reclaim_max_attempts_boundary_matches_process_due() {
        // process_due fails when attempts + 1 >= MAX_ATTEMPTS; reclaim SQL uses the same.
        assert_eq!(MAX_ATTEMPTS, 5);
        let fail_at = MAX_ATTEMPTS - 1;
        let requeue_at = MAX_ATTEMPTS - 2;
        assert!(fail_at.saturating_add(1) >= MAX_ATTEMPTS);
        assert!(requeue_at.saturating_add(1) < MAX_ATTEMPTS);
    }
}
