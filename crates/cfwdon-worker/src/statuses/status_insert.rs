use super::{
    build_status_card_value, find_local_status_by_object_uri, new_status_mention_statements,
    status_from_record,
};
use crate::background_jobs::{JOB_CARD_UNFURL, card_unfurl_payload, soft_enqueue_background_job};
use crate::delivery::create_activity_statements;
use crate::id_utils::generate_entity_id;
use crate::identity::actor_url;
use crate::store::local_polls::{NewStatusPoll, StatusPollOptionRow, StatusPollRow};
use crate::tags::new_status_hashtag_statements;
use crate::time_html::{add_seconds_to_iso_string, now_iso_string, render_status_html};
use crate::tracked_d1::{D1Database, D1PreparedStatement};
use cfwdon_core::AppConfig;
use cfwdon_domain::{
    LocalAccount, LocalReblogPersistenceFacts, LocalStatus, LocalStatusPersistenceFacts,
    LocalStatusRecord, PollDraft, QuoteTargetResolution, StatusDraft, StoredLocalReblogIntent,
    StoredLocalStatusIntent, Visibility,
};
use worker::Result;
use worker::d1::D1Type;

async fn quote_target_resolution(
    db: &D1Database,
    config: &AppConfig,
    quote_of_uri: Option<&str>,
) -> Result<QuoteTargetResolution> {
    let Some(quote_of_uri) = quote_of_uri else {
        return Ok(QuoteTargetResolution::none());
    };
    let target_exists_locally = find_local_status_by_object_uri(db, config, quote_of_uri)
        .await?
        .is_some();
    Ok(QuoteTargetResolution::with_target(target_exists_locally))
}

pub(crate) async fn insert_status(
    db: &D1Database,
    config: &AppConfig,
    account: &LocalAccount,
    draft: &StatusDraft,
    application_id: Option<i64>,
    quote_of_uri: Option<&str>,
    defer_outbox: bool,
    in_reply_to_account_id: Option<String>,
) -> Result<LocalStatus> {
    let quote_resolution = quote_target_resolution(db, config, quote_of_uri).await?;
    let publish_intent = draft
        .clone()
        .into_publish_intent(account, quote_resolution)
        .state;
    let status_id = generate_entity_id(16)?;
    let created_at = now_iso_string()?;
    let card_json =
        build_status_card_value(draft.text()).and_then(|v| serde_json::to_string(&v).ok());
    let stored = publish_intent
        .into_stored_intent(LocalStatusPersistenceFacts {
            status_id: status_id.clone(),
            account_id: account.id().to_owned(),
            ap_id: format!(
                "{}/statuses/{}",
                actor_url(config, account.username()),
                status_id
            ),
            quote_of_uri: quote_of_uri.map(str::to_owned),
            content_html: render_status_html(draft.text()),
            application_id,
            in_reply_to_account_id,
            card_json,
            created_at: created_at.clone(),
        })
        .state;

    let preview = LocalStatus::try_from_record(stored.to_record())
        .map_err(|error| worker::Error::RustError(error.to_string()))?;
    let poll = draft
        .poll()
        .map(|poll| new_status_poll(&stored.status_id, poll, &stored.created_at))
        .transpose()?;
    let (deliveries, mentions) = futures_util::try_join!(
        async {
            // Media posts queue their Create once the media is attached.
            if defer_outbox {
                Ok(Vec::new())
            } else {
                create_activity_statements(db, config, account, &preview, &[], poll.as_ref()).await
            }
        },
        new_status_mention_statements(
            db,
            config,
            &stored.status_id,
            &stored.created_at,
            &stored.text_content,
        ),
    )?;
    // The other rows refer to the status, so it goes first.
    let mut statements = vec![status_insert_statement(db, &stored)?];
    statements.extend(deliveries);
    statements.extend(new_status_hashtag_statements(
        db,
        &stored.status_id,
        &stored.account_id,
        &stored.created_at,
        &stored.text_content,
    )?);
    statements.extend(mentions);
    if let Some(poll) = &poll {
        statements.extend(status_poll_statements(db, poll, &stored.created_at)?);
    }
    db.batch(statements).await?;

    if stored.card_json.is_some() {
        let _ = soft_enqueue_background_job(
            db,
            JOB_CARD_UNFURL,
            &card_unfurl_payload("local", &stored.status_id),
            &stored.created_at,
        )
        .await;
    }

    // `preview` carries every column the INSERT wrote, so skip the re-read.
    Ok(preview)
}

fn status_insert_statement(
    db: &D1Database,
    intent: &StoredLocalStatusIntent,
) -> Result<D1PreparedStatement> {
    let bindings = local_status_insert_bindings(intent);

    db.prepare(
        "INSERT INTO statuses (
            id,
            account_id,
            ap_id,
            in_reply_to_id,
            boost_of_uri,
            quote_of_uri,
            content_html,
            text_content,
            spoiler_text,
            visibility,
            sensitive,
            language,
            quote_approval_policy,
            quote_state,
            application_id,
            in_reply_to_account_id,
            card_json,
            quoted_account_id,
            created_at,
            updated_at
        ) VALUES (
            ?1,
            ?2,
            ?3,
            ?4,
            ?5,
            ?6,
            ?7,
            ?8,
            ?9,
            ?10,
            ?11,
            ?12,
            ?13,
            ?14,
            ?15,
            ?16,
            ?17,
            (SELECT target.account_id FROM statuses target
             WHERE target.ap_id = ?6 AND target.account_id <> ?2),
            ?18,
            ?18
        )",
    )
    .bind_refs(bindings.iter())
}

fn local_status_insert_bindings(intent: &StoredLocalStatusIntent) -> [D1Type<'_>; 18] {
    [
        D1Type::Text(intent.status_id.as_str()),
        D1Type::Text(intent.account_id.as_str()),
        D1Type::Text(intent.ap_id.as_str()),
        intent
            .in_reply_to_id
            .as_deref()
            .map_or(D1Type::Null, D1Type::Text),
        D1Type::Null,
        intent
            .quote_of_uri
            .as_deref()
            .map_or(D1Type::Null, D1Type::Text),
        D1Type::Text(intent.content_html.as_str()),
        D1Type::Text(intent.text_content.as_str()),
        D1Type::Text(intent.spoiler_text.as_str()),
        D1Type::Text(intent.visibility.as_str()),
        D1Type::Integer(i32::from(intent.sensitive)),
        intent
            .language
            .as_deref()
            .map_or(D1Type::Null, D1Type::Text),
        D1Type::Text(intent.quote_approval_policy.as_str()),
        D1Type::Text(intent.quote_state.as_str()),
        intent.application_id.map_or(D1Type::Null, |value| {
            D1Type::Integer(i32::try_from(value).unwrap_or(i32::MAX))
        }),
        intent
            .in_reply_to_account_id
            .as_deref()
            .map_or(D1Type::Null, D1Type::Text),
        intent
            .card_json
            .as_deref()
            .map_or(D1Type::Null, D1Type::Text),
        D1Type::Text(intent.created_at.as_str()),
    ]
}

/// A new boost of `target_uri` by `account`, not stored yet.
pub(crate) fn new_reblog_wrapper(
    config: &AppConfig,
    account: &LocalAccount,
    target_uri: &str,
    visibility: &str,
) -> Result<StoredLocalReblogIntent> {
    let status_id = generate_entity_id(16)?;
    let ap_id = format!(
        "{}/statuses/{}",
        actor_url(config, account.username()),
        status_id
    );
    Ok(StoredLocalReblogIntent::new(LocalReblogPersistenceFacts {
        status_id,
        account_id: account.id().to_owned(),
        ap_id,
        boost_of_uri: target_uri.to_owned(),
        visibility: Visibility::parse(visibility).unwrap_or(Visibility::Public),
        created_at: now_iso_string()?,
    }))
}

pub(crate) fn reblog_wrapper_update_statement(
    db: &D1Database,
    status_id: &str,
    visibility: &str,
    updated_at: &str,
) -> Result<D1PreparedStatement> {
    let bindings = reblog_wrapper_status_update_bindings(status_id, visibility, updated_at);
    db.prepare(
        "UPDATE statuses
         SET visibility = ?2,
             updated_at = ?3
         WHERE id = ?1",
    )
    .bind_refs(bindings.iter())
}

pub(crate) fn reblog_wrapper_insert_statement(
    db: &D1Database,
    intent: &StoredLocalReblogIntent,
) -> Result<D1PreparedStatement> {
    let bindings = local_reblog_insert_bindings(intent);

    db.prepare(
        "INSERT INTO statuses (
            id,
            account_id,
            ap_id,
            in_reply_to_id,
            boost_of_uri,
            quote_of_uri,
            content_html,
            text_content,
            spoiler_text,
            visibility,
            sensitive,
            language,
            quote_approval_policy,
            quote_state,
            created_at,
            updated_at
        ) VALUES (
            ?1,
            ?2,
            ?3,
            ?4,
            ?5,
            ?6,
            ?7,
            ?8,
            ?9,
            ?10,
            ?11,
            ?12,
            ?13,
            ?14,
            ?15,
            ?16
        )",
    )
    .bind_refs(bindings.iter())
}

fn local_reblog_insert_bindings(intent: &StoredLocalReblogIntent) -> [D1Type<'_>; 16] {
    [
        D1Type::Text(intent.status_id.as_str()),
        D1Type::Text(intent.account_id.as_str()),
        D1Type::Text(intent.ap_id.as_str()),
        D1Type::Null,
        D1Type::Text(intent.boost_of_uri.as_str()),
        D1Type::Null,
        D1Type::Text(""),
        D1Type::Text(""),
        D1Type::Text(""),
        D1Type::Text(intent.visibility.as_str()),
        D1Type::Integer(0),
        D1Type::Null,
        D1Type::Text("public"),
        D1Type::Text("accepted"),
        D1Type::Text(intent.created_at.as_str()),
        D1Type::Text(intent.created_at.as_str()),
    ]
}

pub(crate) async fn find_reblog_wrapper_status_by_target_uri(
    db: &D1Database,
    account_id: &str,
    target_uri: &str,
) -> Result<Option<LocalStatus>> {
    let bindings = reblog_wrapper_status_target_bindings(account_id, target_uri);
    db.prepare(
        "SELECT id, account_id, ap_id, in_reply_to_id, boost_of_uri, quote_of_uri, content_html, text_content, spoiler_text, visibility, sensitive, language, quote_approval_policy, quote_state, created_at
         FROM statuses
         WHERE account_id = ?1
           AND boost_of_uri = ?2
         ORDER BY created_at DESC
         LIMIT 1",
    )
    .bind_refs(bindings.iter())?
    .first::<LocalStatusRecord>(None)
    .await
    .and_then(|row| row.map(status_from_record).transpose())
}

fn reblog_wrapper_status_update_bindings<'a>(
    status_id: &'a str,
    visibility: &'a str,
    updated_at: &'a str,
) -> [D1Type<'a>; 3] {
    [
        D1Type::Text(status_id),
        D1Type::Text(visibility),
        D1Type::Text(updated_at),
    ]
}

pub(crate) fn reblog_wrapper_status_target_bindings<'a>(
    account_id: &'a str,
    target_uri: &'a str,
) -> [D1Type<'a>; 2] {
    [D1Type::Text(account_id), D1Type::Text(target_uri)]
}

pub(crate) async fn insert_status_poll(
    db: &D1Database,
    status_id: &str,
    poll: &PollDraft,
    created_at: &str,
) -> Result<()> {
    let poll = new_status_poll(status_id, poll, created_at)?;
    db.batch(status_poll_statements(db, &poll, created_at)?)
        .await?;
    Ok(())
}

fn new_status_poll(status_id: &str, poll: &PollDraft, created_at: &str) -> Result<NewStatusPoll> {
    Ok(NewStatusPoll {
        row: StatusPollRow {
            id: generate_entity_id(16)?,
            status_id: status_id.to_owned(),
            multiple: i32::from(poll.multiple()),
            hide_totals: i32::from(poll.hide_totals()),
            expires_at: add_seconds_to_iso_string(created_at, poll.expires_in_seconds())?,
        },
        options: poll
            .options()
            .iter()
            .map(|title| StatusPollOptionRow {
                title: title.clone(),
                votes_count: 0,
            })
            .collect(),
    })
}

fn status_poll_statements(
    db: &D1Database,
    poll: &NewStatusPoll,
    created_at: &str,
) -> Result<Vec<D1PreparedStatement>> {
    let bindings = status_poll_insert_bindings(&poll.row, created_at);
    let mut statements = vec![
        db.prepare(
            "INSERT INTO status_polls (
            id,
            status_id,
            account_id,
            multiple,
            hide_totals,
            expires_at,
            created_at,
            updated_at
        ) VALUES (
            ?1,
            ?2,
            (SELECT account_id FROM statuses WHERE id = ?2),
            ?3,
            ?4,
            ?5,
            ?6,
            ?6
        )",
        )
        .bind_refs(bindings.iter())?,
    ];

    for (position, option) in poll.options.iter().enumerate() {
        let option_id = generate_entity_id(16)?;
        let bindings =
            status_poll_option_insert_bindings(&option_id, &poll.row.id, &option.title, position);
        statements.push(
            db.prepare(
                "INSERT INTO status_poll_options (
                id,
                poll_id,
                title,
                position,
                votes_count,
                created_at
            ) VALUES (
                ?1,
                ?2,
                ?3,
                ?4,
                0,
                CURRENT_TIMESTAMP
            )",
            )
            .bind_refs(bindings.iter())?,
        );
    }

    Ok(statements)
}

fn status_poll_insert_bindings<'a>(
    poll: &'a StatusPollRow,
    created_at: &'a str,
) -> [D1Type<'a>; 6] {
    [
        D1Type::Text(&poll.id),
        D1Type::Text(&poll.status_id),
        D1Type::Integer(poll.multiple),
        D1Type::Integer(poll.hide_totals),
        D1Type::Text(&poll.expires_at),
        D1Type::Text(created_at),
    ]
}

fn status_poll_option_insert_bindings<'a>(
    option_id: &'a str,
    poll_id: &'a str,
    option: &'a str,
    position: usize,
) -> [D1Type<'a>; 4] {
    [
        D1Type::Text(option_id),
        D1Type::Text(poll_id),
        D1Type::Text(option),
        D1Type::Integer(position as i32),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use cfwdon_domain::Visibility;

    #[test]
    fn local_status_insert_bindings_keep_sql_slot_order_stable() {
        let intent = StoredLocalStatusIntent {
            status_id: "status-1".to_owned(),
            account_id: "acct-1".to_owned(),
            ap_id: "https://social.example/users/alice/statuses/status-1".to_owned(),
            in_reply_to_id: Some("reply-1".to_owned()),
            in_reply_to_account_id: None,
            quote_of_uri: Some("https://remote.example/statuses/quote-1".to_owned()),
            content_html: "<p>hello</p>".to_owned(),
            text_content: "hello".to_owned(),
            spoiler_text: "cw".to_owned(),
            visibility: Visibility::Unlisted,
            sensitive: true,
            language: Some("ja".to_owned()),
            quote_approval_policy: cfwdon_domain::QuoteApprovalPolicy::Followers,
            quote_state: cfwdon_domain::QuoteState::Pending,
            application_id: Some(42),
            card_json: None,
            created_at: "2026-01-02T03:04:05.000Z".to_owned(),
        };
        let bindings = local_status_insert_bindings(&intent);

        assert!(matches!(bindings[0], D1Type::Text("status-1")));
        assert!(matches!(bindings[1], D1Type::Text("acct-1")));
        assert!(matches!(
            bindings[2],
            D1Type::Text("https://social.example/users/alice/statuses/status-1")
        ));
        assert!(matches!(bindings[3], D1Type::Text("reply-1")));
        assert!(matches!(bindings[4], D1Type::Null));
        assert!(matches!(
            bindings[5],
            D1Type::Text("https://remote.example/statuses/quote-1")
        ));
        assert!(matches!(bindings[6], D1Type::Text("<p>hello</p>")));
        assert!(matches!(bindings[7], D1Type::Text("hello")));
        assert!(matches!(bindings[8], D1Type::Text("cw")));
        assert!(matches!(bindings[9], D1Type::Text("unlisted")));
        assert!(matches!(bindings[10], D1Type::Integer(1)));
        assert!(matches!(bindings[11], D1Type::Text("ja")));
        assert!(matches!(bindings[12], D1Type::Text("followers")));
        assert!(matches!(bindings[13], D1Type::Text("pending")));
        assert!(matches!(bindings[14], D1Type::Integer(42)));
        assert!(matches!(bindings[15], D1Type::Null)); // in_reply_to_account_id
        assert!(matches!(bindings[16], D1Type::Null)); // card_json
        assert!(matches!(
            bindings[17],
            D1Type::Text("2026-01-02T03:04:05.000Z")
        ));
    }

    #[test]
    fn local_status_insert_bindings_use_nulls_for_optional_fields() {
        let intent = StoredLocalStatusIntent {
            status_id: "status-1".to_owned(),
            account_id: "acct-1".to_owned(),
            ap_id: "https://social.example/users/alice/statuses/status-1".to_owned(),
            in_reply_to_id: None,
            in_reply_to_account_id: None,
            quote_of_uri: None,
            content_html: "<p>hello</p>".to_owned(),
            text_content: "hello".to_owned(),
            spoiler_text: String::new(),
            visibility: Visibility::Public,
            sensitive: false,
            language: None,
            quote_approval_policy: cfwdon_domain::QuoteApprovalPolicy::Public,
            quote_state: cfwdon_domain::QuoteState::Accepted,
            application_id: None,
            card_json: None,
            created_at: "2026-01-02T03:04:05.000Z".to_owned(),
        };
        let bindings = local_status_insert_bindings(&intent);

        assert!(matches!(bindings[3], D1Type::Null));
        assert!(matches!(bindings[5], D1Type::Null));
        assert!(matches!(bindings[10], D1Type::Integer(0)));
        assert!(matches!(bindings[11], D1Type::Null));
        assert!(matches!(bindings[14], D1Type::Null));
        assert!(matches!(bindings[15], D1Type::Null)); // in_reply_to_account_id
        assert!(matches!(bindings[16], D1Type::Null)); // card_json
    }

    #[test]
    fn stored_local_reblog_intent_maps_storage_fields() {
        let intent = StoredLocalReblogIntent::new(LocalReblogPersistenceFacts {
            status_id: "boost-1".to_owned(),
            account_id: "acct-1".to_owned(),
            ap_id: "https://social.example/users/alice/statuses/boost-1".to_owned(),
            boost_of_uri: "https://remote.example/statuses/target-1".to_owned(),
            visibility: Visibility::Unlisted,
            created_at: "2026-01-02T03:04:05.000Z".to_owned(),
        });

        assert_eq!(intent.status_id, "boost-1");
        assert_eq!(intent.account_id, "acct-1");
        assert_eq!(
            intent.ap_id,
            "https://social.example/users/alice/statuses/boost-1"
        );
        assert_eq!(
            intent.boost_of_uri,
            "https://remote.example/statuses/target-1"
        );
        assert_eq!(intent.visibility, Visibility::Unlisted);
        assert_eq!(intent.created_at, "2026-01-02T03:04:05.000Z");
    }

    #[test]
    fn reblog_wrapper_status_update_bindings_keep_sql_slot_order_stable() {
        let bindings = reblog_wrapper_status_update_bindings(
            "status-1",
            "unlisted",
            "2026-01-02T03:04:05.000Z",
        );

        assert!(matches!(bindings[0], D1Type::Text("status-1")));
        assert!(matches!(bindings[1], D1Type::Text("unlisted")));
        assert!(matches!(
            bindings[2],
            D1Type::Text("2026-01-02T03:04:05.000Z")
        ));
    }

    #[test]
    fn local_reblog_insert_bindings_keep_sql_slot_order_stable() {
        let intent = StoredLocalReblogIntent::new(LocalReblogPersistenceFacts {
            status_id: "boost-1".to_owned(),
            account_id: "acct-1".to_owned(),
            ap_id: "https://social.example/users/alice/statuses/boost-1".to_owned(),
            boost_of_uri: "https://remote.example/statuses/target-1".to_owned(),
            visibility: Visibility::Unlisted,
            created_at: "2026-01-02T03:04:05.000Z".to_owned(),
        });
        let bindings = local_reblog_insert_bindings(&intent);

        assert!(matches!(bindings[0], D1Type::Text("boost-1")));
        assert!(matches!(bindings[1], D1Type::Text("acct-1")));
        assert!(matches!(
            bindings[2],
            D1Type::Text("https://social.example/users/alice/statuses/boost-1")
        ));
        assert!(matches!(bindings[3], D1Type::Null));
        assert!(matches!(
            bindings[4],
            D1Type::Text("https://remote.example/statuses/target-1")
        ));
        assert!(matches!(bindings[5], D1Type::Null));
        assert!(matches!(bindings[6], D1Type::Text("")));
        assert!(matches!(bindings[7], D1Type::Text("")));
        assert!(matches!(bindings[8], D1Type::Text("")));
        assert!(matches!(bindings[9], D1Type::Text("unlisted")));
        assert!(matches!(bindings[10], D1Type::Integer(0)));
        assert!(matches!(bindings[11], D1Type::Null));
        assert!(matches!(bindings[12], D1Type::Text("public")));
        assert!(matches!(bindings[13], D1Type::Text("accepted")));
        assert!(matches!(
            bindings[14],
            D1Type::Text("2026-01-02T03:04:05.000Z")
        ));
        assert!(matches!(
            bindings[15],
            D1Type::Text("2026-01-02T03:04:05.000Z")
        ));
    }

    #[test]
    fn reblog_wrapper_status_target_bindings_keep_sql_slot_order_stable() {
        let bindings =
            reblog_wrapper_status_target_bindings("acct-1", "https://remote.example/statuses/1");

        assert!(matches!(bindings[0], D1Type::Text("acct-1")));
        assert!(matches!(
            bindings[1],
            D1Type::Text("https://remote.example/statuses/1")
        ));
    }

    #[test]
    fn status_poll_insert_bindings_keep_sql_slot_order_stable() {
        let poll = StatusPollRow {
            id: "poll-1".to_owned(),
            status_id: "status-1".to_owned(),
            multiple: 1,
            hide_totals: 0,
            expires_at: "2026-01-02T03:09:05.000Z".to_owned(),
        };
        let bindings = status_poll_insert_bindings(&poll, "2026-01-02T03:04:05.000Z");

        assert!(matches!(bindings[0], D1Type::Text("poll-1")));
        assert!(matches!(bindings[1], D1Type::Text("status-1")));
        assert!(matches!(bindings[2], D1Type::Integer(1)));
        assert!(matches!(bindings[3], D1Type::Integer(0)));
        assert!(matches!(
            bindings[4],
            D1Type::Text("2026-01-02T03:09:05.000Z")
        ));
        assert!(matches!(
            bindings[5],
            D1Type::Text("2026-01-02T03:04:05.000Z")
        ));
    }

    #[test]
    fn status_poll_option_insert_bindings_keep_sql_slot_order_stable() {
        let bindings = status_poll_option_insert_bindings("option-1", "poll-1", "first", 2);

        assert!(matches!(bindings[0], D1Type::Text("option-1")));
        assert!(matches!(bindings[1], D1Type::Text("poll-1")));
        assert!(matches!(bindings[2], D1Type::Text("first")));
        assert!(matches!(bindings[3], D1Type::Integer(2)));
    }
}
