use super::{
    find_reblog_wrapper_status_by_target_uri, local_status_target_uri, new_reblog_wrapper,
    notified_account_binding, reblog_wrapper_insert_statement, reblog_wrapper_update_statement,
    require_status_by_id,
};
use crate::activitypub::build_announce_activity;
use crate::db_utils::d1_results;
use crate::delivery::{announce_delivery_inboxes, targeted_outbox_statements};
use crate::notifications::publish_local_status_interaction_notification_soft;
use crate::push::send_push_notification;
use crate::time_html::now_iso_string;
use crate::tracked_d1::{D1Database, D1PreparedStatement};
use cfwdon_core::AppConfig;
use cfwdon_domain::{LocalAccount, LocalStatus, RemoteStatus};
use serde::Deserialize;
use worker::d1::D1Type;
use worker::{Env, Error, Result};
#[derive(Debug, Deserialize)]
pub(crate) struct ReblogActivityRow {
    pub(crate) ap_activity_id: Option<String>,
    pub(crate) visibility: String,
}

#[derive(Debug, Deserialize)]
struct InteractionAccountIdRow {
    account_id: String,
}

#[derive(Debug, Deserialize)]
struct InteractionActorUriRow {
    remote_actor_uri: String,
}

/// The status a boost points at.
#[derive(Clone, Copy)]
pub(crate) enum ReblogTarget<'a> {
    Local(&'a LocalStatus),
    Remote(&'a RemoteStatus),
}

impl ReblogTarget<'_> {
    fn uri(self) -> String {
        match self {
            Self::Local(status) => local_status_target_uri(status),
            Self::Remote(status) => status.object_uri.clone(),
        }
    }

    fn remote_author_uri(&self) -> Option<&str> {
        match self {
            Self::Local(_) => None,
            Self::Remote(status) => Some(&status.actor_uri),
        }
    }
}

/// Stores `booster`'s boost of `target` and queues its Announce, or updates the
/// boost they already have. The wrapper status, the deliveries and the
/// `reblogs` row are written together: one round trip, all or none.
pub(crate) async fn store_reblog(
    db: &D1Database,
    config: &AppConfig,
    booster: &LocalAccount,
    target: ReblogTarget<'_>,
    visibility: &str,
) -> Result<LocalStatus> {
    let target_uri = target.uri();
    let (existing_wrapper, existing_reblog, inboxes) = futures_util::try_join!(
        find_reblog_wrapper_status_by_target_uri(db, booster.id(), &target_uri),
        find_reblog_activity_by_target_uri(db, booster.id(), &target_uri),
        announce_delivery_inboxes(db, booster.id(), target.remote_author_uri()),
    )?;

    let (wrapper_id, wrapper_statement, new_wrapper) = match existing_wrapper {
        Some(existing) => {
            let update =
                reblog_wrapper_update_statement(db, &existing.id, visibility, &now_iso_string()?)?;
            (existing.id, update, None)
        }
        None => {
            let new = new_reblog_wrapper(config, booster, &target_uri, visibility)?;
            let insert = reblog_wrapper_insert_statement(db, &new)?;
            let status = LocalStatus::try_from_record(new.to_record())
                .map_err(|error| Error::RustError(error.to_string()))?;
            (new.status_id, insert, Some(status))
        }
    };

    let mut statements = vec![wrapper_statement];
    let activity_id = match existing_reblog.and_then(|row| row.ap_activity_id) {
        Some(activity_id) => activity_id,
        None => {
            let (activity_id, payload_json) =
                build_announce_activity(config, booster, &target_uri, visibility)?;
            // The deliveries refer to the wrapper, which this batch stores first.
            statements.extend(targeted_outbox_statements(
                db,
                booster.id(),
                Some(&wrapper_id),
                &payload_json,
                &inboxes,
            )?);
            activity_id
        }
    };
    statements.push(reblog_upsert_statement(
        db,
        booster.id(),
        target,
        &target_uri,
        visibility,
        &activity_id,
    )?);
    db.batch(statements).await?;

    match new_wrapper {
        Some(wrapper) => Ok(wrapper),
        None => require_status_by_id(db, &wrapper_id).await,
    }
}

fn reblog_upsert_statement(
    db: &D1Database,
    account_id: &str,
    target: ReblogTarget<'_>,
    target_uri: &str,
    visibility: &str,
    ap_activity_id: &str,
) -> Result<D1PreparedStatement> {
    match target {
        ReblogTarget::Local(status) => db
            .prepare(
                "INSERT INTO reblogs (
            account_id,
            status_id,
            remote_status_id,
            target_uri,
            visibility,
            ap_activity_id,
            notified_account_id,
            created_at,
            updated_at
        ) VALUES (
            ?1,
            ?2,
            NULL,
            ?3,
            ?4,
            ?5,
            ?6,
            CURRENT_TIMESTAMP,
            CURRENT_TIMESTAMP
        )
        ON CONFLICT(account_id, target_uri) DO UPDATE SET
            status_id = excluded.status_id,
            remote_status_id = NULL,
            visibility = excluded.visibility,
            ap_activity_id = COALESCE(excluded.ap_activity_id, reblogs.ap_activity_id),
            notified_account_id = excluded.notified_account_id,
            updated_at = CURRENT_TIMESTAMP",
            )
            .bind_refs(&[
                D1Type::Text(account_id),
                D1Type::Text(status.id.as_str()),
                D1Type::Text(target_uri),
                D1Type::Text(visibility),
                D1Type::Text(ap_activity_id),
                notified_account_binding(status, account_id),
            ]),
        ReblogTarget::Remote(status) => db
            .prepare(
                "INSERT INTO reblogs (
            account_id,
            status_id,
            remote_status_id,
            target_uri,
            visibility,
            ap_activity_id,
            created_at,
            updated_at
        ) VALUES (
            ?1,
            NULL,
            ?2,
            ?3,
            ?4,
            ?5,
            CURRENT_TIMESTAMP,
            CURRENT_TIMESTAMP
        )
        ON CONFLICT(account_id, target_uri) DO UPDATE SET
            status_id = NULL,
            remote_status_id = excluded.remote_status_id,
            visibility = excluded.visibility,
            ap_activity_id = excluded.ap_activity_id,
            notified_account_id = NULL,
            updated_at = CURRENT_TIMESTAMP",
            )
            .bind_refs(&[
                D1Type::Text(account_id),
                D1Type::Text(status.id.as_str()),
                D1Type::Text(target_uri),
                D1Type::Text(visibility),
                D1Type::Text(ap_activity_id),
            ]),
    }
}

/// Tells the author of `status` about the boost.
pub(crate) async fn notify_local_reblog(
    db: &D1Database,
    config: &AppConfig,
    env: Option<&Env>,
    actor: &LocalAccount,
    status: &LocalStatus,
    visibility: &str,
) {
    let account_id = actor.id();
    // Boosting your own status notifies nobody, as in Mastodon.
    if status.account_id != account_id {
        let _ = send_push_notification(
            db,
            config,
            &status.account_id,
            "reblog",
            serde_json::json!({
                "account_id": account_id,
                "status_id": status.id,
                "visibility": visibility,
            }),
        )
        .await;
    }

    let _ = publish_local_status_interaction_notification_soft(
        env,
        db,
        config,
        &status.account_id,
        actor,
        "reblog",
        status,
    )
    .await;
}

pub(crate) async fn delete_reblog_by_target_uri(
    db: &D1Database,
    account_id: &str,
    target_uri: &str,
) -> Result<()> {
    let bindings = [D1Type::Text(account_id), D1Type::Text(target_uri)];
    db.prepare(
        "DELETE FROM reblogs
         WHERE account_id = ?1
           AND target_uri = ?2",
    )
    .bind_refs(bindings.iter())?
    .run()
    .await?;

    Ok(())
}

pub(crate) async fn find_reblog_activity_by_target_uri(
    db: &D1Database,
    account_id: &str,
    target_uri: &str,
) -> Result<Option<ReblogActivityRow>> {
    let bindings = [D1Type::Text(account_id), D1Type::Text(target_uri)];
    db.prepare(
        "SELECT ap_activity_id, visibility
         FROM reblogs
         WHERE account_id = ?1
           AND target_uri = ?2
         LIMIT 1",
    )
    .bind_refs(bindings.iter())?
    .first::<ReblogActivityRow>(None)
    .await
}

pub(crate) async fn is_local_status_reblogged_by(
    db: &D1Database,
    account_id: &str,
    status: &LocalStatus,
) -> Result<bool> {
    is_reblog_target_for_account(db, account_id, &local_status_target_uri(status)).await
}

pub(crate) async fn is_remote_status_reblogged_by(
    db: &D1Database,
    account_id: &str,
    remote_status_id: &str,
) -> Result<bool> {
    let remote_status_id = D1Type::Text(remote_status_id);
    let account_id = D1Type::Text(account_id);
    let row = db
        .prepare(
            "SELECT 1 AS found
             FROM reblogs
             WHERE account_id = ?1
               AND remote_status_id = ?2
             LIMIT 1",
        )
        .bind_refs(&[account_id, remote_status_id])?
        .first::<serde_json::Value>(None)
        .await?;

    Ok(row.is_some())
}

pub(crate) async fn list_local_reblog_account_ids_for_status(
    db: &D1Database,
    status_id: &str,
    limit: u32,
) -> Result<Vec<String>> {
    list_interaction_account_ids(
        db,
        "SELECT account_id
         FROM reblogs
         WHERE status_id = ?1
         ORDER BY created_at DESC
         LIMIT ?2",
        status_id,
        limit,
    )
    .await
}

pub(crate) async fn list_local_reblog_account_ids_for_remote_status(
    db: &D1Database,
    remote_status_id: &str,
    limit: u32,
) -> Result<Vec<String>> {
    list_interaction_account_ids(
        db,
        "SELECT account_id
         FROM reblogs
         WHERE remote_status_id = ?1
         ORDER BY created_at DESC
         LIMIT ?2",
        remote_status_id,
        limit,
    )
    .await
}

pub(crate) async fn list_remote_reblog_actor_uris_for_status(
    db: &D1Database,
    status_id: &str,
    limit: u32,
) -> Result<Vec<String>> {
    list_interaction_actor_uris(
        db,
        "SELECT remote_actor_uri
         FROM remote_reblogs
         WHERE status_id = ?1
         ORDER BY created_at DESC
         LIMIT ?2",
        status_id,
        limit,
    )
    .await
}

async fn is_reblog_target_for_account(
    db: &D1Database,
    account_id: &str,
    target_uri: &str,
) -> Result<bool> {
    let bindings = [D1Type::Text(account_id), D1Type::Text(target_uri)];
    let row = db
        .prepare(
            "SELECT 1 AS found
             FROM reblogs
             WHERE account_id = ?1
               AND target_uri = ?2
             LIMIT 1",
        )
        .bind_refs(bindings.iter())?
        .first::<serde_json::Value>(None)
        .await?;

    Ok(row.is_some())
}

async fn list_interaction_account_ids(
    db: &D1Database,
    sql: &str,
    target_id: &str,
    limit: u32,
) -> Result<Vec<String>> {
    let bindings = [D1Type::Text(target_id), D1Type::Integer(limit as i32)];
    let result = db.prepare(sql).bind_refs(bindings.iter())?.all().await?;

    Ok(d1_results::<InteractionAccountIdRow>(&result)?
        .into_iter()
        .map(|row| row.account_id)
        .collect())
}

async fn list_interaction_actor_uris(
    db: &D1Database,
    sql: &str,
    target_id: &str,
    limit: u32,
) -> Result<Vec<String>> {
    let bindings = [D1Type::Text(target_id), D1Type::Integer(limit as i32)];
    let result = db.prepare(sql).bind_refs(bindings.iter())?.all().await?;

    Ok(d1_results::<InteractionActorUriRow>(&result)?
        .into_iter()
        .map(|row| row.remote_actor_uri)
        .collect())
}
