import type { CustomEmoji } from "@/domain/emoji/custom-emoji";
import * as v from "valibot";
import { NonEmptyString, maybeNull } from "@/infrastructure/mastodon/parsers/definitions";

export const parseCustomEmoji = v.pipe(
  v.object({
    shortcode: NonEmptyString,
    url: v.string(),
    static_url: v.optional(v.string()),
    visible_in_picker: v.optional(v.boolean()),
    category: maybeNull(v.string()),
  }),
  v.transform(
    (value): CustomEmoji => ({
      shortcode: value.shortcode,
      url: value.url,
      staticUrl: value.static_url ?? value.url,
      visibleInPicker: value.visible_in_picker ?? true,
      category: value.category ?? null,
    }),
  ),
);

export const parseCustomEmojiList = v.array(parseCustomEmoji);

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
