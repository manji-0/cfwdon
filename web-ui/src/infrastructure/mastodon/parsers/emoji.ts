import type { CustomEmoji } from "@/domain/emoji/custom-emoji";
import { type } from "arktype";

export const parseCustomEmoji = type({
  shortcode: "string>0",
  url: "string",
  "static_url?": "string",
  "visible_in_picker?": "boolean",
  "category?": "string | null",
}).pipe(
  (value): CustomEmoji => ({
    shortcode: value.shortcode,
    url: value.url,
    staticUrl: value.static_url ?? value.url,
    visibleInPicker: value.visible_in_picker ?? true,
    category: value.category ?? null,
  }),
);

export const parseCustomEmojiList = type(parseCustomEmoji, "[]");

type EmbeddedEmojiPayload = Readonly<{ shortcode: string; url: string; static_url?: string }>;

/** Emojis embedded in a status or account; they are never listed in the picker. */
export const toCustomEmojis = (
  emojis: ReadonlyArray<EmbeddedEmojiPayload> | undefined,
): ReadonlyArray<CustomEmoji> =>
  (emojis ?? []).map((emoji) => ({
    shortcode: emoji.shortcode,
    url: emoji.url,
    staticUrl: emoji.static_url ?? emoji.url,
    visibleInPicker: false,
    category: null,
  }));
