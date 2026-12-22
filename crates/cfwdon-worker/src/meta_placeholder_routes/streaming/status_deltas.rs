use crate::auth::find_account_by_id;
use crate::db_utils::{d1_results, json_string_array, sql_in_json_each};
use crate::media::find_media_attachments_by_status_id;
use crate::remote::{find_remote_status_by_id, load_remote_status_updated_at};
use crate::statuses::{
    build_local_status_response, build_remote_status_response, find_status_by_id,
    is_local_status_thread_muted_by, load_in_reply_to_account_id, load_status_updated_at,
};
use crate::store::relationship::is_muted_actor;
use crate::store::remote::find_remote_actor_by_actor_uri;
use crate::streaming_types::StreamingEvent;
use crate::time_html::now_iso_string;
use crate::tracked_d1::D1Database;
use cfwdon_domain::{LocalStatus, RemoteStatus};
use serde::Deserialize;
use std::collections::HashSet;
use worker::Result;
use worker::d1::D1Type;

pub(super) async fn streaming_status_delta_events(
    db: &D1Database,
    config: &cfwdon_core::AppConfig,
    viewer: Option<&cfwdon_domain::LocalAccount>,
    tracked_status_ids: &[String],
    deleted_status_ids: &mut HashSet<String>,
    updated_status_ids: &mut HashSet<String>,
) -> Result<Vec<StreamingEvent>> {
    let mut events = Vec::new();
    let pending_status_ids = tracked_status_ids
        .iter()
        .rev()
        .take(200)
        .filter(|status_id| {
            !streaming_status_delta_already_recorded(
                status_id,
                deleted_status_ids,
                updated_status_ids,
            )
        })
        .collect::<Vec<_>>();
    let unedited_status_ids = load_unedited_status_ids(db, &pending_status_ids).await?;

    for status_id in pending_status_ids {
        if unedited_status_ids.contains(status_id) {
            continue;
        }
        append_streaming_status_delta_event(
            db,
            config,
            viewer,
            status_id,
            deleted_status_ids,
            updated_status_ids,
            &mut events,
        )
        .await?;
    }

    Ok(events)
}

#[derive(Deserialize)]
struct StatusIdRow {
    id: String,
}

fn unedited_status_ids_sql() -> String {
    let in_ids = sql_in_json_each(1);
    format!(
        "SELECT id FROM statuses
         WHERE id {in_ids} AND (updated_at IS NULL OR updated_at = created_at)
         UNION ALL
         SELECT id FROM remote_statuses
         WHERE id {in_ids} AND (updated_at IS NULL OR updated_at = published_at)"
    )
}

/// The ids whose status still exists as published. They have no event to
/// send, so one query settles them. Remote statuses store their time of
/// receipt in `updated_at`, so they count as edited until their first event.
async fn load_unedited_status_ids(
    db: &D1Database,
    status_ids: &[&String],
) -> Result<HashSet<String>> {
    if status_ids.is_empty() {
        return Ok(HashSet::new());
    }
    let ids_json = json_string_array(status_ids);
    let binding = D1Type::Text(ids_json.as_str());
    let result = db
        .prepare(unedited_status_ids_sql())
        .bind_refs(&binding)?
        .all()
        .await?;
    Ok(d1_results::<StatusIdRow>(&result)?
        .into_iter()
        .map(|row| row.id)
        .collect())
}

async fn append_streaming_status_delta_event(
    db: &D1Database,
    config: &cfwdon_core::AppConfig,
    viewer: Option<&cfwdon_domain::LocalAccount>,
    status_id: &str,
    deleted_status_ids: &mut HashSet<String>,
    updated_status_ids: &mut HashSet<String>,
    events: &mut Vec<StreamingEvent>,
) -> Result<()> {
    if let Some(status) = find_status_by_id(db, status_id).await? {
        if let Some(event) =
            streaming_local_status_update_event(db, config, viewer, &status).await?
        {
            updated_status_ids.insert(status.id.clone());
            events.push(event);
        }
        return Ok(());
    }

    if let Some(status) = find_remote_status_by_id(db, status_id).await? {
        if let Some(event) =
            streaming_remote_status_update_event(db, config, viewer, &status).await?
        {
            updated_status_ids.insert(status.id.clone());
            events.push(event);
        }
        return Ok(());
    }

    deleted_status_ids.insert(status_id.to_owned());
    events.push(streaming_status_delete_event(status_id, now_iso_string()?));
    Ok(())
}

pub(super) fn streaming_status_delta_already_recorded(
    status_id: &str,
    deleted_status_ids: &HashSet<String>,
    updated_status_ids: &HashSet<String>,
) -> bool {
    deleted_status_ids.contains(status_id) || updated_status_ids.contains(status_id)
}

pub(super) async fn streaming_local_status_update_event(
    db: &D1Database,
    config: &cfwdon_core::AppConfig,
    viewer: Option<&cfwdon_domain::LocalAccount>,
    status: &LocalStatus,
) -> Result<Option<StreamingEvent>> {
    let Some(updated_at) = load_status_updated_at(db, &status.id).await? else {
        return Ok(None);
    };
    if updated_at == status.created_at {
        return Ok(None);
    }
    let Some(account) = find_account_by_id(db, &status.account_id).await? else {
        return Ok(None);
    };
    if let Some(viewer) = viewer
        && is_local_status_thread_muted_by(db, viewer.id(), status).await?
    {
        return Ok(None);
    }
    let media = find_media_attachments_by_status_id(db, &status.id).await?;
    let payload = build_local_status_response(
        db,
        config,
        viewer,
        status,
        &account,
        load_in_reply_to_account_id(db, status).await?,
        media,
    )
    .await?;
    let data = serde_json::to_string(&payload).map_err(|error| {
        worker::Error::RustError(format!(
            "failed to serialize streaming local status update payload: {error}"
        ))
    })?;

    Ok(Some(StreamingEvent {
        created_at: updated_at,
        id: status.id.clone(),
        event: "status.update",
        data,
    }))
}

pub(super) async fn streaming_remote_status_update_event(
    db: &D1Database,
    config: &cfwdon_core::AppConfig,
    viewer: Option<&cfwdon_domain::LocalAccount>,
    status: &RemoteStatus,
) -> Result<Option<StreamingEvent>> {
    let Some(updated_at) = load_remote_status_updated_at(db, &status.id).await? else {
        return Ok(None);
    };
    if updated_at == status.published_at {
        return Ok(None);
    }
    if let Some(viewer) = viewer
        && is_muted_actor(db, viewer.id(), &status.actor_uri).await?
    {
        return Ok(None);
    }
    let Some(actor) = find_remote_actor_by_actor_uri(db, &status.actor_uri).await? else {
        return Ok(None);
    };
    let payload = build_remote_status_response(db, config, viewer, status, &actor).await?;
    let data = serde_json::to_string(&payload).map_err(|error| {
        worker::Error::RustError(format!(
            "failed to serialize streaming remote status update payload: {error}"
        ))
    })?;

    Ok(Some(StreamingEvent {
        created_at: updated_at,
        id: status.id.clone(),
        event: "status.update",
        data,
    }))
}

pub(super) fn streaming_status_delete_event(status_id: &str, created_at: String) -> StreamingEvent {
    StreamingEvent {
        created_at,
        id: status_id.to_owned(),
        event: "delete",
        data: status_id.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streaming_status_delta_already_recorded_skips_deleted_or_updated_ids() {
        let deleted_status_ids = HashSet::from(["deleted-1".to_owned()]);
        let updated_status_ids = HashSet::from(["updated-1".to_owned()]);

        assert!(streaming_status_delta_already_recorded(
            "deleted-1",
            &deleted_status_ids,
            &updated_status_ids
        ));
        assert!(streaming_status_delta_already_recorded(
            "updated-1",
            &deleted_status_ids,
            &updated_status_ids
        ));
        assert!(!streaming_status_delta_already_recorded(
            "fresh-1",
            &deleted_status_ids,
            &updated_status_ids
        ));
    }

    #[test]
    fn streaming_status_delete_event_matches_mastodon_delete_shape() {
        let event = streaming_status_delete_event("status-1", "2026-05-01T00:00:00Z".to_owned());

        assert_eq!(event.created_at, "2026-05-01T00:00:00Z");
        assert_eq!(event.id, "status-1");
        assert_eq!(event.event, "delete");
        assert_eq!(event.data, "status-1");
    }
}
