//! The admin UI's `/api/cfwdon/admin/invites`. Mastodon has no admin REST API
//! for invites.

use super::guard::{AdminAuthorization, authorize_admin_request};
use super::mastodon_admin::{
    AdminParams, admin_record_not_found, admin_route_id, admin_validation_error,
};
use crate::db_session::bind_request_d1;
use crate::identity::instance_base_url;
use crate::oauth_apps::auth0_login_configured;
use crate::runtime_config::load_config;
use crate::store::invites::{
    INVITE_PATH_PREFIX, InviteRow, delete_invite, insert_invite, list_invites,
};
use crate::time_html::{is_iso_timestamp_in_past, timestamp_to_mastodon_iso8601};
use worker::{Request, Response, Result, RouteContext};

const INVITE_FIELDS: &[&str] = &["comment", "expires_in"];
const LIST_LIMIT: u32 = 200;
const DAY_SECONDS: u64 = 86_400;
const DEFAULT_EXPIRES_IN: u64 = 7 * DAY_SECONDS;
const MAX_EXPIRES_IN: u64 = 30 * DAY_SECONDS;
/// Mastodon's `Invite::COMMENT_SIZE_LIMIT`.
const COMMENT_MAX_CHARS: usize = 420;

fn invite_state(redeemed: bool, expired: bool) -> &'static str {
    match (redeemed, expired) {
        (true, _) => "used",
        (false, true) => "expired",
        (false, false) => "active",
    }
}

fn admin_invite_document(row: &InviteRow, base_url: &str) -> Result<serde_json::Value> {
    Ok(serde_json::json!({
        "id": row.id.to_string(),
        "url": format!("{base_url}{INVITE_PATH_PREFIX}{}", row.code),
        "state": invite_state(row.redeemed_at.is_some(), is_iso_timestamp_in_past(&row.expires_at)?),
        "comment": row.comment,
        "created_at": timestamp_to_mastodon_iso8601(&row.created_at),
        "expires_at": timestamp_to_mastodon_iso8601(&row.expires_at),
        "used_at": row.redeemed_at.as_deref().map(timestamp_to_mastodon_iso8601),
        "used_by": row.redeemed_by,
    }))
}

fn invite_fields(params: &AdminParams) -> std::result::Result<(String, u64), &'static str> {
    let comment = params.text("comment").flatten().unwrap_or_default();
    if comment.chars().count() > COMMENT_MAX_CHARS {
        return Err("Validation failed: Comment is too long (maximum is 420 characters)");
    }
    let expires_in = match params.text("expires_in").flatten() {
        None => DEFAULT_EXPIRES_IN,
        Some(raw) => raw
            .parse::<u64>()
            .ok()
            .filter(|seconds| (1..=MAX_EXPIRES_IN).contains(seconds))
            .ok_or("Validation failed: Expires in must be between 1 second and 30 days")?,
    };
    Ok((comment, expires_in))
}

pub(super) async fn admin_invites_list_response(
    req: Request,
    ctx: RouteContext<()>,
) -> Result<Response> {
    if let AdminAuthorization::Denied(response) = authorize_admin_request(&req, &ctx).await? {
        return Ok(response);
    }
    let config = load_config(&ctx);
    let db = bind_request_d1(&ctx, &config)?;
    let base_url = instance_base_url(&config);
    let documents = list_invites(&db, LIST_LIMIT)
        .await?
        .iter()
        .map(|row| admin_invite_document(row, &base_url))
        .collect::<Result<Vec<_>>>()?;
    Response::from_json(&documents)
}

pub(super) async fn admin_invite_create_response(
    mut req: Request,
    ctx: RouteContext<()>,
) -> Result<Response> {
    if let AdminAuthorization::Denied(response) = authorize_admin_request(&req, &ctx).await? {
        return Ok(response);
    }
    let config = load_config(&ctx);
    if !auth0_login_configured(&config) {
        return admin_validation_error("Invites need Auth0 login, which is not configured");
    }
    let params = match AdminParams::from_request(&mut req, INVITE_FIELDS).await {
        Ok(params) => params,
        Err(message) => return admin_validation_error(&message),
    };
    let (comment, expires_in) = match invite_fields(&params) {
        Ok(fields) => fields,
        Err(message) => return admin_validation_error(message),
    };
    let db = bind_request_d1(&ctx, &config)?;
    match insert_invite(&db, &comment, expires_in).await? {
        Some(row) => {
            Response::from_json(&admin_invite_document(&row, &instance_base_url(&config))?)
        }
        None => admin_record_not_found(),
    }
}

pub(super) async fn admin_invite_delete_response(
    req: Request,
    ctx: RouteContext<()>,
) -> Result<Response> {
    if let AdminAuthorization::Denied(response) = authorize_admin_request(&req, &ctx).await? {
        return Ok(response);
    }
    let Some(id) = admin_route_id(&ctx) else {
        return admin_record_not_found();
    };
    let config = load_config(&ctx);
    let db = bind_request_d1(&ctx, &config)?;
    if delete_invite(&db, id).await? {
        Response::from_json(&serde_json::json!({}))
    } else {
        admin_record_not_found()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(body: serde_json::Value) -> std::result::Result<(String, u64), &'static str> {
        invite_fields(&AdminParams::from_json(body))
    }

    #[test]
    fn an_invite_lasts_a_week_unless_told_otherwise() {
        assert_eq!(
            fields(serde_json::json!({})),
            Ok((String::new(), DEFAULT_EXPIRES_IN))
        );
        assert_eq!(
            fields(serde_json::json!({ "comment": " Alice ", "expires_in": 86400 })),
            Ok(("Alice".to_owned(), 86_400))
        );
    }

    #[test]
    fn an_invite_always_expires_within_thirty_days() {
        for expires_in in ["0", "-1", "2592001", "never"] {
            assert!(
                fields(serde_json::json!({ "expires_in": expires_in })).is_err(),
                "{expires_in}"
            );
        }
    }

    #[test]
    fn a_used_invite_stays_used_after_it_expires() {
        assert_eq!(invite_state(true, true), "used");
        assert_eq!(invite_state(false, true), "expired");
        assert_eq!(invite_state(false, false), "active");
    }
}
