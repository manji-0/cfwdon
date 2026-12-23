//! `/invite/:code`: the page an invited person signs up on.
//!
//! The e-mail always comes from a verified Auth0 session, never from the form,
//! so an invite cannot make an account for somebody else's address. Without
//! Auth0 there is no such session and no invite is usable.

use super::account_registration::{
    AccountRegistrationValidation, account_registration_api_details, insert_registered_account,
    normalized_registration_username, registration_uniqueness,
};
use crate::auth::{extract_authenticated_user, find_credential_account_by_email};
use crate::db_session::bind_request_d1;
use crate::id_utils::generate_entity_id;
use crate::ip_blocks::ip_sign_up_decision;
use crate::oauth_apps::{
    AUTHORIZE_PAGE_STYLE, auth0_login_configured, auth0_login_redirect_response, constant_time_eq,
    html_response, redirect_response,
};
use crate::request_utils::parse_optional_bool;
use crate::runtime_config::load_config;
use crate::store::invites::invite_is_usable;
use crate::time_html::escape_html;
use crate::tracked_d1::D1Database;
use crate::web_ui::web_app_url;
use cfwdon_core::AppConfig;
use cfwdon_domain::{AccountApproval, SignUpInvitation, sign_up_approval};
use std::collections::BTreeMap;
use worker::{Request, Response, Result, RouteContext, console_error};

const CSRF_COOKIE: &str = "cfwdon_invite_csrf";

const INVITE_PAGE_STYLE: &str = r#"
a.button { display: inline-flex; align-items: center; min-height: 44px; padding: 0 18px; border-radius: 8px; background: var(--accent); color: white; font-weight: 800; text-decoration: none; }
a.button:hover { background: var(--accent-hover); }
.body { padding: 28px 32px 32px; }
label.check { display: flex; align-items: flex-start; gap: 10px; }
label.check input:not([type="hidden"]) { width: 20px; min-height: 20px; flex: none; margin: 0; }
details { color: var(--muted); font-size: 0.9rem; line-height: 1.6; }
@media (max-width: 560px) { .body { padding-left: 20px; padding-right: 20px; } }
"#;

#[derive(Debug, PartialEq, Eq)]
enum InvitePage<'a> {
    /// Unknown, used, expired, or deleted: a visitor cannot tell which.
    Unavailable,
    /// The client address is in a `sign_up_block` range.
    Refused,
    SignIn,
    AlreadyRegistered,
    Form {
        email: &'a str,
        username: &'a str,
        error: Option<&'a str>,
        csrf_token: &'a str,
    },
    /// The account exists but its address needs an admin's approval.
    AwaitingApproval,
}

impl InvitePage<'_> {
    fn status(&self) -> u16 {
        match self {
            Self::Unavailable => 404,
            Self::Refused => 403,
            Self::Form { error: Some(_), .. } => 422,
            Self::SignIn | Self::AlreadyRegistered | Self::Form { .. } | Self::AwaitingApproval => {
                200
            }
        }
    }

    fn title(&self) -> &'static str {
        match self {
            Self::Unavailable => "この招待は使えません",
            Self::Refused => "登録できません",
            Self::SignIn => "招待が届いています",
            Self::AlreadyRegistered => "登録済みです",
            Self::Form { .. } => "アカウントを作成",
            Self::AwaitingApproval => "承認をお待ちください",
        }
    }

    fn body(&self, config: &AppConfig, app_url: &str) -> String {
        let app_link = |label: &str| {
            format!(
                "<div class=\"body\"><div class=\"actions\"><a class=\"button\" href=\"{}\">{label}</a></div></div>",
                escape_html(app_url)
            )
        };
        match self {
            Self::Unavailable | Self::Refused | Self::AwaitingApproval => String::new(),
            Self::SignIn => "<div class=\"body\"><div class=\"actions\"><a class=\"button\" href=\"?login=1\">ログインして続ける</a></div></div>".to_owned(),
            Self::AlreadyRegistered => app_link("アプリを開く"),
            Self::Form {
                email,
                username,
                error,
                csrf_token,
            } => {
                let error = error
                    .map(|error| format!("<p class=\"error\" role=\"alert\">{}</p>", escape_html(error)))
                    .unwrap_or_default();
                let policies = [
                    ("利用規約", config.terms_of_service_html.as_deref()),
                    ("プライバシーポリシー", config.privacy_policy_html.as_deref()),
                ]
                .into_iter()
                .filter_map(|(name, html)| {
                    html.map(|html| format!("<details><summary>{name}</summary>{html}</details>"))
                })
                .collect::<String>();
                format!(
                    "<form method=\"post\">{error}<input type=\"hidden\" name=\"csrf_token\" value=\"{csrf}\"><dl><dt>メール</dt><dd>{email}</dd></dl><div class=\"field-stack\"><label>ユーザー名（半角英数字と _。あとから変更できません） <input name=\"username\" value=\"{username}\" autocomplete=\"username\" autocapitalize=\"off\" spellcheck=\"false\" pattern=\"[A-Za-z0-9_]+\" required></label>{policies}<label class=\"check\"><input type=\"checkbox\" name=\"agreement\" value=\"true\" required> <span>このサーバーの利用規約とプライバシーポリシーに同意します</span></label></div><div class=\"actions\"><button type=\"submit\">アカウントを作成</button></div></form>",
                    csrf = escape_html(csrf_token),
                    email = escape_html(email),
                    username = escape_html(username),
                )
            }
        }
    }

    fn summary(&self) -> &'static str {
        match self {
            Self::Unavailable => {
                "リンクが間違っているか、すでに使われたか、期限が切れています。招待してくれた人に新しいリンクを頼んでください。"
            }
            Self::Refused => "お使いのネットワークからは登録できません。",
            Self::SignIn => {
                "まずログインしてください。初めての方は、ログイン画面で新規登録できます。確認メールが届いたら、メール内のリンクを開いてから、この招待リンクをもう一度開いてください。"
            }
            Self::AlreadyRegistered => {
                "ログイン中のメールアドレスには、すでにアカウントがあります。このままアプリを使えます。"
            }
            Self::Form { .. } => "ユーザー名を決めると、アカウントができます。",
            Self::AwaitingApproval => {
                "アカウントは作成済みです。管理者が承認すると使えるようになります。"
            }
        }
    }

    fn html(&self, config: &AppConfig, app_url: &str) -> String {
        format!(
            "<!doctype html><html lang=\"ja\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><meta name=\"robots\" content=\"noindex\"><title>{title} - {instance}</title><style>{AUTHORIZE_PAGE_STYLE}{INVITE_PAGE_STYLE}</style></head><body><main><section class=\"authorize-panel\"><header class=\"authorize-header\"><p class=\"eyebrow\">{instance}</p><h1>{title}</h1><p class=\"summary\">{summary}</p></header>{body}</section></main></body></html>",
            title = self.title(),
            instance = escape_html(&config.instance_name),
            summary = self.summary(),
            body = self.body(config, app_url),
        )
    }
}

/// The first problem with the form, in the page's language.
fn form_error(details: &BTreeMap<&'static str, Vec<String>>, username_taken: bool) -> String {
    if username_taken {
        "そのユーザー名はすでに使われています。"
    } else if details.contains_key("username") {
        "ユーザー名は半角英数字と _ で入力してください。"
    } else if details.contains_key("agreement") {
        "登録するには、利用規約とプライバシーポリシーへの同意が必要です。"
    } else {
        "入力内容を確認してください。"
    }
    .to_owned()
}

/// What someone who already has an account sees instead of the sign-up.
async fn existing_account_page(
    db: &D1Database,
    email: &str,
) -> Result<Option<InvitePage<'static>>> {
    Ok(find_credential_account_by_email(db, email)
        .await?
        .map(|credential| match credential.approval {
            AccountApproval::Approved => InvitePage::AlreadyRegistered,
            AccountApproval::Pending => InvitePage::AwaitingApproval,
        }))
}

struct InviteRequest<'a> {
    req: &'a Request,
    config: &'a AppConfig,
}

impl InviteRequest<'_> {
    fn page(&self, page: &InvitePage<'_>) -> Result<Response> {
        let app_url = web_app_url(self.config, self.req)?;
        let mut response = html_response(&page.html(self.config, app_url.as_str()), page.status())?;
        let headers = response.headers_mut();
        headers.set("Cache-Control", "no-store")?;
        // The code is in the URL; keep it out of other sites' logs.
        headers.set("Referrer-Policy", "same-origin")?;
        headers.set("X-Frame-Options", "DENY")?;
        Ok(response)
    }

    fn form(&self, email: &str, username: &str, error: Option<&str>) -> Result<Response> {
        let csrf_token = generate_entity_id(32)?;
        let mut response = self.page(&InvitePage::Form {
            email,
            username,
            error,
            csrf_token: &csrf_token,
        })?;
        response.headers_mut().append(
            "Set-Cookie",
            &format!(
                "{CSRF_COOKIE}={csrf_token}; Path=/invite; HttpOnly; SameSite=Lax; Secure; Max-Age=3600"
            ),
        )?;
        Ok(response)
    }

    fn csrf_matches(&self, submitted: Option<&str>) -> Result<bool> {
        let cookie = crate::auth::request_cookie_value(self.req, CSRF_COOKIE)?;
        Ok(match (cookie.as_deref(), submitted) {
            (Some(cookie), Some(submitted)) if !cookie.is_empty() => {
                constant_time_eq(cookie.as_bytes(), submitted.as_bytes())
            }
            _ => false,
        })
    }
}

pub(crate) async fn invite_response(req: Request, ctx: RouteContext<()>) -> Result<Response> {
    let config = load_config(&ctx);
    let db = bind_request_d1(&ctx, &config)?;
    let mut form_req = req.clone_mut()?;
    let page = InviteRequest {
        req: &req,
        config: &config,
    };
    let code = ctx.param("code").map(String::as_str).unwrap_or_default();
    if !auth0_login_configured(&config) {
        return page.page(&InvitePage::Unavailable);
    }
    let user = extract_authenticated_user(&req, &config).await?;
    // Before the invite: whoever just used it may open the link again.
    if let Some(user) = &user
        && let Some(existing) = existing_account_page(&db, &user.email).await?
    {
        return page.page(&existing);
    }
    if !invite_is_usable(&db, code).await? {
        return page.page(&InvitePage::Unavailable);
    }
    let Some(user) = user else {
        let mut url = req.url()?;
        if url.query() == Some("login=1") {
            url.set_query(None);
            return auth0_login_redirect_response(&config, &url, &url);
        }
        return page.page(&InvitePage::SignIn);
    };
    let email = user.email.as_str();
    let Ok(approval) = sign_up_approval(
        config.registrations_mode,
        ip_sign_up_decision(&req, &db).await,
        SignUpInvitation::Invited,
    ) else {
        return page.page(&InvitePage::Refused);
    };
    if req.method().as_ref() != "POST" {
        return page.form(email, "", None);
    }

    let form = form_req.form_data().await?;
    let username = normalized_registration_username(form.get_field("username"));
    let typed = username.as_deref().unwrap_or_default();
    if !page.csrf_matches(form.get_field("csrf_token").as_deref())? {
        return page.form(
            email,
            typed,
            Some("ページの有効期限が切れました。もう一度送信してください。"),
        );
    }
    let uniqueness = registration_uniqueness(&db, username.as_deref(), Some(email)).await?;
    let username_taken = uniqueness.username_taken;
    let details = account_registration_api_details(
        &AccountRegistrationValidation {
            username: username.clone(),
            email: Some(email.to_owned()),
            // Auth0 holds the credential; the account gets no password.
            password_present: true,
            agreement: parse_optional_bool(form.get_field("agreement").as_deref())
                .unwrap_or_default(),
        },
        uniqueness,
        None,
    );
    if !details.is_empty() {
        return page.form(email, typed, Some(&form_error(&details, username_taken)));
    }

    if let Err(error) =
        insert_registered_account(&db, &config, typed, email, approval, None, Some(code)).await
    {
        console_error!("invite sign-up failed: {error}");
        // Another request got there first with this invite, e-mail or
        // username, or a step after the account insert failed. Anything else
        // is a fault.
        if let Some(existing) = existing_account_page(&db, email).await? {
            return page.page(&existing);
        }
        if !invite_is_usable(&db, code).await? {
            return page.page(&InvitePage::Unavailable);
        }
        if registration_uniqueness(&db, Some(typed), None)
            .await?
            .username_taken
        {
            let error = form_error(&BTreeMap::new(), true);
            return page.form(email, typed, Some(&error));
        }
        return Err(error);
    }
    match approval {
        AccountApproval::Approved => redirect_response(web_app_url(&config, &req)?.as_str()),
        AccountApproval::Pending => page.page(&InvitePage::AwaitingApproval),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form<'a>(username: &'a str, error: Option<&'a str>) -> InvitePage<'a> {
        InvitePage::Form {
            email: "alice@example.com",
            username,
            error,
            csrf_token: "csrf-1",
        }
    }

    #[test]
    fn form_shows_the_verified_email_but_does_not_submit_it() {
        let html = form("", None).html(&AppConfig::default(), "https://social.example/app");
        assert!(html.contains("<dd>alice@example.com</dd>"));
        assert!(!html.contains("name=\"email\""));
        assert!(html.contains("name=\"csrf_token\" value=\"csrf-1\""));
    }

    #[test]
    fn submitted_text_is_escaped() {
        let html = form("\"><script>", Some("<b>"))
            .html(&AppConfig::default(), "https://social.example/app");
        assert!(!html.contains("<script>"));
        assert!(!html.contains("<b>"));
    }

    #[test]
    fn a_rejected_form_answers_422_and_a_dead_invite_404() {
        assert_eq!(form("a", None).status(), 200);
        assert_eq!(form("a", Some("x")).status(), 422);
        assert_eq!(InvitePage::Unavailable.status(), 404);
        assert_eq!(InvitePage::Refused.status(), 403);
    }
}
