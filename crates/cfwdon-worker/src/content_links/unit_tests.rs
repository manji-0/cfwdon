use super::{
    LinkTargets, MentionLink, decode_entities, linkify_status_html, linkify_urls_in_html,
    sanitize_remote_status_html,
};
use crate::time_html::render_status_html;
use cfwdon_core::AppConfig;

fn config() -> AppConfig {
    AppConfig::new("social.example", "cfwdon", "test")
}

fn url_anchor(url: &str) -> String {
    format!(
        "<a href=\"{url}\" target=\"_blank\" rel=\"nofollow noopener noreferrer\" translate=\"no\">{url}</a>"
    )
}

fn hashtag_anchor(name: &str) -> String {
    format!(
        "<a href=\"https://social.example/tags/{}\" class=\"mention hashtag\" rel=\"tag\">#<span>{name}</span></a>",
        name.to_ascii_lowercase()
    )
}

fn mention_anchor(href: &str, username: &str) -> String {
    format!(
        "<span class=\"h-card\" translate=\"no\"><a href=\"{href}\" class=\"u-url mention\">@<span>{username}</span></a></span>"
    )
}

fn mentions(config: &AppConfig) -> Vec<MentionLink> {
    [
        serde_json::json!({"acct": "alice", "url": "https://social.example/@alice"}),
        serde_json::json!({"acct": "Bob@remote.example", "url": "https://remote.example/@Bob"}),
    ]
    .iter()
    .filter_map(|mention| MentionLink::from_mastodon_mention(mention, config))
    .collect()
}

fn link_status(text: &str) -> String {
    let config = config();
    let mentions = mentions(&config);
    linkify_status_html(
        &render_status_html(text),
        &LinkTargets::new(&config, &mentions),
    )
}

#[test]
fn render_status_html_links_bare_urls() {
    assert_eq!(
        render_status_html("see https://example.com/path and http://a.example"),
        format!(
            "<p>see {} and {}</p>",
            url_anchor("https://example.com/path"),
            url_anchor("http://a.example")
        )
    );
}

#[test]
fn urls_keep_escaped_ampersand() {
    assert_eq!(
        render_status_html("https://a.example/?x=1&y=2"),
        format!("<p>{}</p>", url_anchor("https://a.example/?x=1&amp;y=2"))
    );
}

#[test]
fn urls_end_at_quotes_and_angle_brackets() {
    assert_eq!(
        render_status_html("\"https://a.example/x\" 'https://b.example' <https://c.example>"),
        format!(
            "<p>&quot;{}&quot; &#39;{}&#39; &lt;{}&gt;</p>",
            url_anchor("https://a.example/x"),
            url_anchor("https://b.example"),
            url_anchor("https://c.example")
        )
    );
}

#[test]
fn urls_drop_trailing_punctuation_and_stop_at_japanese_text() {
    assert_eq!(
        render_status_html("見て(https://example.com/a)。https://example.com/b.だそうで"),
        format!(
            "<p>見て({})。{}.だそうで</p>",
            url_anchor("https://example.com/a"),
            url_anchor("https://example.com/b")
        )
    );
}

#[test]
fn urls_keep_balanced_parentheses() {
    assert_eq!(
        render_status_html("https://en.wikipedia.org/wiki/Rust_(language)"),
        format!(
            "<p>{}</p>",
            url_anchor("https://en.wikipedia.org/wiki/Rust_(language)")
        )
    );
}

#[test]
fn urls_keep_letters_after_a_numeric_segment() {
    assert_eq!(
        render_status_html("https://example.com/items/2024abc"),
        format!("<p>{}</p>", url_anchor("https://example.com/items/2024abc"))
    );
}

#[test]
fn non_urls_stay_plain() {
    assert_eq!(
        render_status_html("xhttps://example.com https:// ftp://example.com"),
        "<p>xhttps://example.com https:// ftp://example.com</p>"
    );
}

#[test]
fn linkify_is_idempotent_and_skips_anchors() {
    let once = link_status("a https://example.com/?q=1&r=2 #Rust @alice b");
    let config = config();
    let mentions = mentions(&config);
    assert_eq!(
        linkify_status_html(&once, &LinkTargets::new(&config, &mentions)),
        once
    );

    let existing = "<p><a href=\"https://example.com\">https://example.com #tag</a></p>";
    assert_eq!(linkify_urls_in_html(existing), existing);
}

#[test]
fn legacy_stored_content_gets_linked() {
    assert_eq!(
        linkify_urls_in_html("<p>old<br />https://example.com/x</p>"),
        format!("<p>old<br />{}</p>", url_anchor("https://example.com/x"))
    );
}

#[test]
fn hashtags_link_to_the_local_tag_page() {
    assert_eq!(
        link_status("#Rust と #cfwdon_dev"),
        format!(
            "<p>{} と {}</p>",
            hashtag_anchor("Rust"),
            hashtag_anchor("cfwdon_dev")
        )
    );
}

#[test]
fn hashtags_skip_entities_url_fragments_and_glued_words() {
    assert_eq!(
        link_status("it's a#b #123 https://example.com/#frag"),
        format!(
            "<p>it&#39;s a#b #123 {}</p>",
            url_anchor("https://example.com/#frag")
        )
    );
}

#[test]
fn mentions_link_only_resolved_accounts() {
    assert_eq!(
        link_status("@alice @Bob@remote.example. @carol foo@alice.example"),
        format!(
            "<p>{} {}. @carol foo@alice.example</p>",
            mention_anchor("https://social.example/@alice", "alice"),
            mention_anchor("https://remote.example/@Bob", "Bob"),
        )
    );
}

#[test]
fn local_mention_with_instance_domain_resolves() {
    assert_eq!(
        link_status("@alice@social.example"),
        format!(
            "<p>{}</p>",
            mention_anchor("https://social.example/@alice", "alice")
        )
    );
}

#[test]
fn activitypub_mention_tags_resolve() {
    let config = config();
    let link = MentionLink::from_activitypub_tag(
        &serde_json::json!({"type": "Mention", "name": "@alice", "href": "https://social.example/users/alice"}),
        &config,
    );
    assert_eq!(
        link,
        Some(MentionLink {
            acct: "alice@social.example".to_owned(),
            href: "https://social.example/users/alice".to_owned(),
        })
    );
    assert_eq!(
        MentionLink::from_activitypub_tag(
            &serde_json::json!({"type": "Hashtag", "name": "#x", "href": "https://x"}),
            &config,
        ),
        None
    );
}

#[test]
fn remote_html_keeps_mastodon_links_and_classes() {
    let html = sanitize_remote_status_html(concat!(
        r#"<p><span class="h-card" translate="no"><a href="https://remote.example/@bob" class="u-url mention">@<span>bob</span></a></span> "#,
        r#"<a href="https://example.com/a/very/long/path?x=1&amp;y=2" rel="nofollow noopener" target="_blank"><span class="invisible">https://</span><span class="ellipsis">example.com/a/very/</span><span class="invisible">long/path</span></a> "#,
        r#"<a href="https://remote.example/tags/rust" class="mention hashtag" rel="tag">#<span>rust</span></a></p>"#,
    ));
    assert_eq!(
        html,
        concat!(
            r#"<p><span class="h-card"><a href="https://remote.example/@bob" class="u-url mention" target="_blank" rel="nofollow noopener noreferrer">@<span>bob</span></a></span> "#,
            r#"<a href="https://example.com/a/very/long/path?x=1&amp;y=2" target="_blank" rel="nofollow noopener noreferrer"><span class="invisible">https://</span><span class="ellipsis">example.com/a/very/</span><span class="invisible">long/path</span></a> "#,
            r#"<a href="https://remote.example/tags/rust" class="mention hashtag" target="_blank" rel="nofollow noopener noreferrer">#<span>rust</span></a></p>"#,
        )
    );
}

#[test]
fn remote_html_keeps_custom_link_text() {
    assert_eq!(
        sanitize_remote_status_html(
            r#"<p>詳しくは<a href="https://example.com/doc">こちら</a></p>"#
        ),
        r#"<p>詳しくは<a href="https://example.com/doc" target="_blank" rel="nofollow noopener noreferrer">こちら</a></p>"#
    );
}

#[test]
fn remote_html_strips_unsafe_markup() {
    let html = sanitize_remote_status_html(concat!(
        r#"<p onclick="alert(1)" style="x">hi <script>alert(2)</script><style>p{}</style>"#,
        r#"<a href="javascript:alert(3)">x</a> <a href='data:text/html,1'>y</a>"#,
        r#"<img src="https://e.example/i.png" onerror="alert(4)"><b>bold</b><!-- c --></p>"#,
    ));
    assert_eq!(
        html,
        "<p>hi x y<b>bold</b></p>".replace("<b>bold</b>", "bold")
    );
}

#[test]
fn remote_html_escapes_text_and_attribute_breakouts() {
    assert_eq!(
        sanitize_remote_status_html(
            r#"<p>a &lt;b&gt; &amp; "q" <a href="https://e.example/&quot;onmouseover=&quot;x" class="mention evil">l</a></p>"#
        ),
        r#"<p>a &lt;b&gt; &amp; &quot;q&quot; <a href="https://e.example/&quot;onmouseover=&quot;x" class="mention" target="_blank" rel="nofollow noopener noreferrer">l</a></p>"#
    );
}

#[test]
fn remote_html_balances_tags_and_wraps_bare_text() {
    assert_eq!(
        sanitize_remote_status_html("<p>open <span>x</p></span></a>"),
        "<p>open <span>x</span></p>"
    );
    assert_eq!(
        sanitize_remote_status_html("plain https://example.com"),
        format!("<p>plain {}</p>", url_anchor("https://example.com"))
    );
    assert_eq!(sanitize_remote_status_html(""), "<p></p>");
}

#[test]
fn decode_entities_handles_named_and_numeric() {
    assert_eq!(
        decode_entities("&amp;&lt;&gt;&quot;&#39;&#x27;&#12354;&nbsp;&bogus; & x"),
        "&<>\"''あ &bogus; & x"
    );
}
