use super::{LocalAccount, LocalStatusViewerStatePreload};
use crate::identity::actor_url;
use crate::relationship::is_local_follower_authorized;
use crate::responses::MastodonStatusResponse;
use crate::store::relationship::{is_blocking_actor, is_muted_actor};
use crate::store::remote::RemoteActorRow;
use crate::tracked_d1::D1Database;
use cfwdon_core::AppConfig;
use cfwdon_domain::{LocalStatus, RemoteStatus};
use worker::{Result, d1::D1Type};

pub(crate) fn quote_document_with_state(
    state: &str,
    quoted_status: serde_json::Value,
) -> serde_json::Value {
    serde_json::json!({
        "state": state,
        "quoted_status": quoted_status,
    })
}

pub(crate) fn pending_quote_document() -> serde_json::Value {
    quote_placeholder_document("pending")
}

pub(crate) fn quote_placeholder_document(state: &str) -> serde_json::Value {
    serde_json::json!({
        "state": state,
        "quoted_status": serde_json::Value::Null,
    })
}

pub(crate) fn unauthorized_quote_document() -> serde_json::Value {
    quote_placeholder_document("unauthorized")
}

pub(crate) fn quote_state_uses_placeholder(state: &str) -> bool {
    matches!(state, "revoked" | "rejected" | "unauthorized" | "deleted")
}

pub(crate) fn quote_document_for_local_state(
    local_quote_state: Option<&str>,
) -> Option<serde_json::Value> {
    match local_quote_state {
        Some("pending") => Some(pending_quote_document()),
        Some(state) if quote_state_uses_placeholder(state) => {
            Some(quote_placeholder_document(state))
        }
        _ => None,
    }
}

pub(crate) fn quote_document_from_response(
    state: &str,
    response: MastodonStatusResponse,
) -> serde_json::Value {
    quote_document_with_state(
        state,
        serde_json::to_value(response).unwrap_or(serde_json::Value::Null),
    )
}

pub(crate) fn remote_quote_visibility_is_embeddable(visibility: &str) -> bool {
    matches!(visibility, "public" | "unlisted")
}

pub(crate) fn accepted_quote_document_state() -> &'static str {
    "accepted"
}

async fn viewer_blocks_domain(db: &D1Database, account_id: &str, domain: &str) -> Result<bool> {
    let bindings = [D1Type::Text(account_id), D1Type::Text(domain)];
    let row = db
        .prepare(
            "SELECT 1 AS found
             FROM account_domain_blocks
             WHERE account_id = ?1
               AND domain = ?2
             LIMIT 1",
        )
        .bind_refs(bindings.iter())?
        .first::<serde_json::Value>(None)
        .await?;

    Ok(row.is_some())
}

async fn quote_state_for_local_quoted_status(
    db: &D1Database,
    config: &AppConfig,
    viewer: &LocalAccount,
    quoted_account: &LocalAccount,
) -> Result<Option<&'static str>> {
    let quoted_actor_uri = actor_url(config, quoted_account.username());
    let (blocked, muted) = futures_util::try_join!(
        is_blocking_actor(db, viewer.id(), &quoted_actor_uri),
        is_muted_actor(db, viewer.id(), &quoted_actor_uri),
    )?;
    Ok(quote_relationship_state(blocked, false, muted))
}

async fn quote_state_for_remote_quoted_status(
    db: &D1Database,
    viewer: &LocalAccount,
    actor: &RemoteActorRow,
) -> Result<Option<&'static str>> {
    let (blocked, domain_blocked, muted) = futures_util::try_join!(
        is_blocking_actor(db, viewer.id(), &actor.actor_uri),
        viewer_blocks_domain(db, viewer.id(), &actor.domain),
        is_muted_actor(db, viewer.id(), &actor.actor_uri),
    )?;
    Ok(quote_relationship_state(blocked, domain_blocked, muted))
}

/// The checks run in one wave; the placeholder keeps the old precedence.
fn quote_relationship_state(
    blocked_account: bool,
    blocked_domain: bool,
    muted_account: bool,
) -> Option<&'static str> {
    if blocked_account {
        Some("blocked_account")
    } else if blocked_domain {
        Some("blocked_domain")
    } else if muted_account {
        Some("muted_account")
    } else {
        None
    }
}

pub(crate) async fn local_quoted_status_document_state(
    db: &D1Database,
    config: &AppConfig,
    viewer: Option<&LocalAccount>,
    local_account: &LocalAccount,
) -> Result<&'static str> {
    let Some(viewer) = viewer else {
        return Ok(accepted_quote_document_state());
    };
    Ok(
        quote_state_for_local_quoted_status(db, config, viewer, local_account)
            .await?
            .unwrap_or(accepted_quote_document_state()),
    )
}

pub(crate) async fn remote_quoted_status_document_state(
    db: &D1Database,
    viewer: Option<&LocalAccount>,
    actor: &RemoteActorRow,
) -> Result<&'static str> {
    let Some(viewer) = viewer else {
        return Ok(accepted_quote_document_state());
    };
    Ok(quote_state_for_remote_quoted_status(db, viewer, actor)
        .await?
        .unwrap_or(accepted_quote_document_state()))
}

pub(crate) fn effective_local_quote_approval_policy(status: &LocalStatus) -> &'static str {
    status.effective_quote_approval_policy().as_str()
}

pub(crate) async fn build_local_quote_approval(
    db: &D1Database,
    status: &LocalStatus,
    viewer: Option<&LocalAccount>,
    owner: &LocalAccount,
    viewer_state_preload: Option<&LocalStatusViewerStatePreload>,
) -> Result<serde_json::Value> {
    let policy = effective_local_quote_approval_policy(status);
    let automatic = match policy {
        "public" => vec![serde_json::json!("public")],
        "followers" => vec![serde_json::json!("followers")],
        _ => Vec::new(),
    };
    let current_user = match policy {
        "public" => "automatic",
        "followers" => {
            if viewer
                .map(|viewer| viewer.id() == owner.id())
                .unwrap_or(false)
            {
                "automatic"
            } else if let Some(viewer) = viewer {
                let follows = match viewer_state_preload {
                    Some(preload) => preload.follows_quote_owner(owner.id()),
                    None => is_local_follower_authorized(db, viewer.id(), owner.id()).await?,
                };
                if follows { "automatic" } else { "denied" }
            } else {
                "denied"
            }
        }
        _ => {
            if viewer
                .map(|viewer| viewer.id() == owner.id())
                .unwrap_or(false)
            {
                "automatic"
            } else {
                "denied"
            }
        }
    };

    Ok(serde_json::json!({
        "automatic": automatic,
        "manual": [],
        "current_user": current_user,
    }))
}

pub(crate) fn build_remote_quote_approval(status: &RemoteStatus) -> serde_json::Value {
    if !matches!(status.visibility.as_str(), "public" | "unlisted") {
        return serde_json::json!({
            "automatic": [],
            "manual": [],
            "current_user": "denied",
        });
    }

    serde_json::json!({
        "automatic": [],
        "manual": ["unsupported_policy"],
        "current_user": "manual",
    })
}

#[cfg(test)]
mod tests {
    use super::{
        accepted_quote_document_state, quote_relationship_state, quote_state_uses_placeholder,
        remote_quote_visibility_is_embeddable, unauthorized_quote_document,
    };

    #[test]
    fn quote_state_uses_placeholder_for_terminal_states() {
        assert!(quote_state_uses_placeholder("revoked"));
        assert!(quote_state_uses_placeholder("rejected"));
        assert!(quote_state_uses_placeholder("unauthorized"));
        assert!(quote_state_uses_placeholder("deleted"));
        assert!(!quote_state_uses_placeholder("pending"));
        assert!(!quote_state_uses_placeholder("accepted"));
    }

    #[test]
    fn remote_quote_visibility_is_embeddable_for_public_timelines() {
        assert!(remote_quote_visibility_is_embeddable("public"));
        assert!(remote_quote_visibility_is_embeddable("unlisted"));
        assert!(!remote_quote_visibility_is_embeddable("private"));
        assert!(!remote_quote_visibility_is_embeddable("direct"));
    }

    #[test]
    fn accepted_quote_document_state_matches_mastodon_state_name() {
        assert_eq!(accepted_quote_document_state(), "accepted");
    }

    #[test]
    fn unauthorized_quote_document_uses_placeholder_shape() {
        let document = unauthorized_quote_document();

        assert_eq!(document["state"], serde_json::json!("unauthorized"));
        assert_eq!(document["quoted_status"], serde_json::Value::Null);
    }

    #[test]
    fn quote_relationship_state_keeps_block_before_domain_before_mute() {
        assert_eq!(
            quote_relationship_state(true, true, true),
            Some("blocked_account")
        );
        assert_eq!(
            quote_relationship_state(false, true, true),
            Some("blocked_domain")
        );
        assert_eq!(
            quote_relationship_state(false, false, true),
            Some("muted_account")
        );
        assert_eq!(quote_relationship_state(false, false, false), None);
    }
}
