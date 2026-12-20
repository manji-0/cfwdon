import type { StatusSource } from "@/domain/status/source";
import * as v from "valibot";
import { CustomEmojiApi, NonEmptyString } from "@/infrastructure/mastodon/parsers/definitions";
import { toCustomEmojis } from "@/infrastructure/mastodon/parsers/emoji";

export const parseStatusSource = v.pipe(
  v.object({
    id: NonEmptyString,
    text: v.string(),
    spoiler_text: v.string(),
  }),
  v.transform(
    (value): StatusSource => ({
      id: value.id,
      text: value.text,
      spoilerText: value.spoiler_text,
    }),
  ),
);

export const parseStatusEditList = v.array(
  v.pipe(
    v.object({
      content: v.string(),
      spoiler_text: v.optional(v.string()),
      created_at: v.string(),
      emojis: v.optional(v.array(CustomEmojiApi)),
    }),
    v.transform((entry) => ({
      content: entry.content,
      emojis: toCustomEmojis(entry.emojis),
      spoilerText: entry.spoiler_text ?? "",
      createdAt: entry.created_at,
    })),
  ),
);

export const parseStatusTranslation = v.pipe(
  v.object({
    content: v.string(),
    spoiler_text: v.optional(v.string()),
    detected_source_language: v.optional(v.string()),
    language: v.optional(v.string()),
    provider: v.optional(v.string()),
  }),
  v.transform((value) => ({
    content: value.content,
    spoilerText: value.spoiler_text ?? "",
    detectedSourceLanguage: value.detected_source_language ?? "",
    language: value.language ?? "",
    provider: value.provider ?? "",
  })),
);
