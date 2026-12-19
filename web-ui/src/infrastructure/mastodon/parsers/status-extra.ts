import type { StatusSource } from "@/domain/status/source";
import { type } from "arktype";
import { toCustomEmojis } from "@/infrastructure/mastodon/parsers/emoji";

export const parseStatusSource = type({
  id: "string>0",
  text: "string",
  spoiler_text: "string",
}).pipe(
  (value): StatusSource => ({
    id: value.id,
    text: value.text,
    spoilerText: value.spoiler_text,
  }),
);

export const parseStatusEditList = type(
  {
    content: "string",
    "spoiler_text?": "string",
    created_at: "string",
    "emojis?": type({ shortcode: "string>0", url: "string", "static_url?": "string" }).array(),
  },
  "[]",
).pipe((value) =>
  value.map((entry) => ({
    content: entry.content,
    emojis: toCustomEmojis(entry.emojis),
    spoilerText: entry.spoiler_text ?? "",
    createdAt: entry.created_at,
  })),
);

export const parseStatusTranslation = type({
  content: "string",
  "spoiler_text?": "string",
  "detected_source_language?": "string",
  "language?": "string",
  "provider?": "string",
}).pipe((value) => ({
  content: value.content,
  spoilerText: value.spoiler_text ?? "",
  detectedSourceLanguage: value.detected_source_language ?? "",
  language: value.language ?? "",
  provider: value.provider ?? "",
}));
