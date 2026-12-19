import { AppRoute } from "@/domain/navigation/route";

const TAG_OR_TEXT = /(<[^>]+>)/;

/** `@user` or `@user@host.tld`, not email and not `/@user` URL paths. */
const MENTION_PATTERN =
  "(?<![A-Za-z0-9_./=%?&])@([A-Za-z0-9_]+)(?:@((?:[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?\\.)+[A-Za-z]{2,}))?";

/** RFC 3986 unreserved/reserved characters allowed in https URLs. */
const HTTPS_URL_PATTERN = /https:\/\/[\w\-._~:/?#[\]@!$&'()*+,;=%]+/gi;

const mentionHref = (acct: string): string =>
  AppRoute.absoluteHref(AppRoute.search(`@${acct}`));

const escapeHtmlAttr = (value: string): string =>
  value.replace(/&/g, "&amp;").replace(/"/g, "&quot;");

const escapeHtmlText = (value: string): string =>
  value.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");

const wrapMention = (raw: string, username: string, domain: string | undefined): string => {
  const acct = domain ? `${username}@${domain}` : username;
  return `<a class="mention" href="${mentionHref(acct)}">${raw}</a>`;
};

const isAnchorOpen = (tag: string): boolean => /^<a(\s|>|\/)/i.test(tag);

const isAnchorClose = (tag: string): boolean => /^<\/a\b/i.test(tag);

/** Trim trailing punctuation and latin text glued after a numeric path segment. */
export const normalizeHttpsUrl = (raw: string): string => {
  const url = raw.replace(/[.,;:!?)}\]'"]+$/, "");
  const hashIndex = url.indexOf("#");
  const hash = hashIndex === -1 ? "" : url.slice(hashIndex);
  const beforeHash = hashIndex === -1 ? url : url.slice(0, hashIndex);
  const queryIndex = beforeHash.indexOf("?");
  const query = queryIndex === -1 ? "" : beforeHash.slice(queryIndex);
  const pathAndOrigin = queryIndex === -1 ? beforeHash : beforeHash.slice(0, queryIndex);
  const degluedPath = pathAndOrigin.replace(/(\/\d+)([a-z][a-z]{1,})$/i, "$1");
  return `${degluedPath}${query}${hash}`;
};

const wrapHttpsUrl = (raw: string): string => {
  const url = normalizeHttpsUrl(raw);
  if (url.length <= "https://".length) {
    return raw;
  }
  const trailing = raw.slice(url.length);
  const link = `<a class="status-link" href="${escapeHtmlAttr(url)}" rel="nofollow noopener noreferrer" target="_blank">${escapeHtmlText(url)}</a>`;
  return trailing.length > 0 ? `${link}${escapeHtmlText(trailing)}` : link;
};

const linkifyHttpsUrls = (text: string): string =>
  text.replace(HTTPS_URL_PATTERN, (raw) => wrapHttpsUrl(raw));

const linkifyMentionsInText = (text: string): string =>
  text.replace(new RegExp(MENTION_PATTERN, "g"), (raw, username: string, domain?: string) =>
    wrapMention(raw, username, domain),
  );

const linkifyText = (text: string): string => linkifyMentionsInText(linkifyHttpsUrls(text));

const classOf = (tag: string): string[] =>
  (/\sclass="([^"]*)"/i.exec(tag)?.[1] ?? "").split(/\s+/);

const hrefHost = (tag: string): string | undefined => {
  const href = /\shref="([^"]*)"/i.exec(tag)?.[1];
  if (href === undefined) {
    return undefined;
  }
  try {
    return new URL(href.replace(/&amp;/g, "&")).host;
  } catch {
    return undefined;
  }
};

/** In-app links replace the href and drop `target`, so they stay in this tab. */
const withHref = (tag: string, href: string): string =>
  tag
    .replace(/\shref="[^"]*"/i, ` href="${escapeHtmlAttr(href)}"`)
    .replace(/\starget="[^"]*"/i, "");

/**
 * Point a server-rendered `mention` / `hashtag` anchor at the in-app route,
 * so it opens inside the web UI instead of the remote profile or tag page.
 */
const inAppAnchorTag = (openTag: string, innerText: string): string => {
  const classes = classOf(openTag);
  if (classes.includes("hashtag")) {
    const name = innerText.replace(/^#/, "");
    return name.length > 0 ? withHref(openTag, AppRoute.absoluteHref(AppRoute.tag(name))) : openTag;
  }
  if (classes.includes("mention")) {
    const username = innerText.replace(/^@/, "").split("@")[0] ?? "";
    const host = hrefHost(openTag);
    if (username.length === 0 || host === undefined) {
      return openTag;
    }
    const acct = host === globalThis.location?.host ? username : `${username}@${host}`;
    return withHref(openTag, mentionHref(acct));
  }
  return openTag;
};

const textOf = (parts: readonly string[]): string =>
  parts
    .filter((part) => !part.startsWith("<"))
    .join("")
    .replace(/&amp;/g, "&");

/**
 * Linkify `https://` URLs and `@user` mentions in sanitized status HTML, and
 * route server-rendered mention and hashtag anchors in-app.
 */
export const linkifyMentionsInHtml = (html: string): string => {
  const output: string[] = [];
  let anchor: { openTag: string; parts: string[] } | undefined;
  let nestedAnchors = 0;
  for (const part of html.split(TAG_OR_TEXT)) {
    if (anchor !== undefined) {
      if (isAnchorOpen(part)) {
        nestedAnchors += 1;
      } else if (isAnchorClose(part)) {
        if (nestedAnchors === 0) {
          output.push(inAppAnchorTag(anchor.openTag, textOf(anchor.parts)), ...anchor.parts, part);
          anchor = undefined;
          continue;
        }
        nestedAnchors -= 1;
      }
      anchor.parts.push(part);
      continue;
    }
    if (isAnchorOpen(part)) {
      anchor = { openTag: part, parts: [] };
      continue;
    }
    output.push(part.startsWith("<") || part.length === 0 ? part : linkifyText(part));
  }
  if (anchor !== undefined) {
    output.push(anchor.openTag, ...anchor.parts);
  }
  return output.join("");
};
