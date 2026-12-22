use super::{NotificationTimeWindow, StoredTimestampFormat};
use crate::db_utils::d1_results;
use crate::statuses::statuses_from_records;
use crate::tracked_d1::D1Database;
use cfwdon_domain::{LocalStatus, LocalStatusRecord};
use serde::Deserialize;
use worker::Result;
use worker::d1::D1Type;
#[derive(Debug, Deserialize)]
pub(crate) struct RemoteStatusNotificationRow {
    pub(crate) id: String,
    pub(crate) actor_uri: String,
    pub(crate) object_uri: String,
    pub(crate) url: Option<String>,
    pub(crate) in_reply_to_uri: Option<String>,
    pub(crate) boost_of_uri: Option<String>,
    pub(crate) quote_of_uri: Option<String>,
    pub(crate) content_html: String,
    #[serde(default)]
    pub(crate) text_content: String,
    pub(crate) spoiler_text: String,
    pub(crate) visibility: String,
    pub(crate) sensitive: i32,
    pub(crate) language: Option<String>,
    #[serde(default = "crate::remote::default_remote_quote_state")]
    pub(crate) quote_state: String,
    pub(crate) published_at: String,
    #[serde(default)]
    pub(crate) edited_at: Option<String>,
    #[serde(default)]
    pub(crate) card_json: Option<String>,
    #[serde(default)]
    pub(crate) federated_emojis_json: String,
    #[serde(default)]
    pub(crate) in_reply_to_id: Option<String>,
}

pub(crate) async fn list_local_status_notifications_for_account(
    db: &D1Database,
    account_id: &str,
    limit: u32,
    window: &NotificationTimeWindow,
) -> Result<Vec<LocalStatus>> {
    let bounds = window.sql_bounds(StoredTimestampFormat::Iso);
    let mut bindings = vec![D1Type::Text(account_id), D1Type::Integer(limit as i32)];
    bindings.extend(bounds.bindings());
    let result = db
        .prepare(format!(
            "SELECT s.id, s.account_id, s.ap_id, s.in_reply_to_id, s.boost_of_uri, s.quote_of_uri, s.content_html, s.text_content, s.spoiler_text, s.visibility, s.sensitive, s.language, s.quote_approval_policy, s.quote_state, s.created_at, s.updated_at
             FROM follows f
             CROSS JOIN statuses s
               ON s.account_id = f.target_account_id
             WHERE f.follower_account_id = ?1
               AND f.state = 'accepted'
               AND f.notify = 1
               AND s.account_id != ?1
               AND s.created_at >= strftime('%Y-%m-%dT%H:%M:%S', f.updated_at){}
             ORDER BY s.created_at DESC
             LIMIT ?2",
            bounds.clause("s.created_at", 3)
        ))
        .bind_refs(bindings.iter())?
        .all()
        .await?;

    d1_results::<LocalStatusRecord>(&result).and_then(statuses_from_records)
}

pub(crate) async fn list_remote_status_notifications_for_account(
    db: &D1Database,
    account_id: &str,
    limit: u32,
    window: &NotificationTimeWindow,
) -> Result<Vec<RemoteStatusNotificationRow>> {
    let bounds = window.sql_bounds(StoredTimestampFormat::Iso);
    let mut bindings = vec![D1Type::Text(account_id), D1Type::Integer(limit as i32)];
    bindings.extend(bounds.bindings());
    let result = db
        .prepare(format!(
            "SELECT rs.id, rs.actor_uri, rs.object_uri, rs.url, rs.in_reply_to_uri, rs.boost_of_uri, rs.quote_of_uri, rs.content_html, rs.text_content, rs.spoiler_text, rs.visibility, rs.sensitive, rs.language, rs.quote_state, rs.published_at
             FROM remote_statuses rs
             JOIN follows f
               ON f.target_actor_uri = rs.actor_uri
              AND f.follower_account_id = ?1
              AND f.state = 'accepted'
              AND f.notify = 1
             WHERE rs.published_at >= strftime('%Y-%m-%dT%H:%M:%S', f.updated_at){}
             ORDER BY rs.published_at DESC
             LIMIT ?2",
            bounds.clause("rs.published_at", 3)
        ))
        .bind_refs(bindings.iter())?
        .all()
        .await?;

    d1_results::<RemoteStatusNotificationRow>(&result)
}
