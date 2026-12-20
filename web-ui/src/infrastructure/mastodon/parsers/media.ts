import * as v from "valibot";
import { MediaAttachment, type UploadedMedia } from "@/domain/media/attachment";
import { NonEmptyString, maybeNull } from "@/infrastructure/mastodon/parsers/definitions";

export const parseUploadedMedia = v.pipe(
  v.object({
    id: NonEmptyString,
    type: v.string(),
    url: v.string(),
    preview_url: v.optional(v.string()),
    description: maybeNull(v.string()),
  }),
  v.transform(
    (value): UploadedMedia => ({
      kind: MediaAttachment.fromApi(value.type),
      id: value.id,
      url: value.url,
      previewUrl: value.preview_url ?? value.url,
      description: value.description ?? null,
    }),
  ),
);
