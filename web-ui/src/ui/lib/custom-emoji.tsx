import type { ReactNode } from "react";
import type { CustomEmoji } from "@/domain/emoji/custom-emoji";

const SHORTCODE = /:([A-Za-z0-9_]+):/g;
const TAG_OR_TEXT = /(<[^>]+>)/;

const isHttpUrl = (value: string): boolean => /^https?:\/\//i.test(value);

const escapeAttr = (value: string): string =>
  value
    .replace(/&/g, "&amp;")
    .replace(/"/g, "&quot;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;");

const emojiMap = (emojis: ReadonlyArray<CustomEmoji>): ReadonlyMap<string, CustomEmoji> =>
  new Map(emojis.filter((emoji) => isHttpUrl(emoji.url)).map((emoji) => [emoji.shortcode, emoji]));

const emojiImgHtml = (emoji: CustomEmoji): string => {
  const label = escapeAttr(`:${emoji.shortcode}:`);
  return `<img class="custom-emoji" src="${escapeAttr(emoji.url)}" alt="${label}" title="${label}" draggable="false" loading="lazy" />`;
};

/** Replace `:shortcode:` in the text of sanitized HTML with the status's custom emoji images. */
export const emojifyHtml = (html: string, emojis: ReadonlyArray<CustomEmoji>): string => {
  if (emojis.length === 0 || !html.includes(":")) {
    return html;
  }
  const byShortcode = emojiMap(emojis);
  return html
    .split(TAG_OR_TEXT)
    .map((part) =>
      part.startsWith("<")
        ? part
        : part.replace(SHORTCODE, (raw, shortcode: string) => {
            const emoji = byShortcode.get(shortcode);
            return emoji ? emojiImgHtml(emoji) : raw;
          }),
    )
    .join("");
};

/** Plain text (a display name or CW) with `:shortcode:` rendered as custom emoji images. */
export const EmojiText = ({
  text,
  emojis,
}: Readonly<{ text: string; emojis: ReadonlyArray<CustomEmoji> }>) => {
  if (emojis.length === 0 || !text.includes(":")) {
    return <>{text}</>;
  }
  const byShortcode = emojiMap(emojis);
  const nodes: ReactNode[] = [];
  let cursor = 0;
  for (const match of text.matchAll(SHORTCODE)) {
    const emoji = byShortcode.get(match[1] ?? "");
    if (!emoji) {
      continue;
    }
    nodes.push(text.slice(cursor, match.index));
    nodes.push(
      <img
        key={match.index}
        className="custom-emoji"
        src={emoji.url}
        alt={match[0]}
        title={match[0]}
        draggable={false}
        loading="lazy"
      />,
    );
    cursor = match.index + match[0].length;
  }
  nodes.push(text.slice(cursor));
  return <>{nodes}</>;
};
