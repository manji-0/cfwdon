import type { AccountRef } from "@/domain/account/account";
import { MediaAttachment } from "@/domain/media/attachment";
import { PreviewCard } from "@/domain/status/preview-card";
import {
  Status,
  type OriginalStatus,
  type StatusContext,
} from "@/domain/status/status";
import { Visibility } from "@/domain/status/visibility";
import * as v from "valibot";
import { StatusPayloadApi, type StatusPayload } from "@/infrastructure/mastodon/parsers/definitions";
import { toCustomEmojis } from "@/infrastructure/mastodon/parsers/emoji";
import { toPoll } from "@/infrastructure/mastodon/parsers/poll";

const toAccountRef = (account: StatusPayload["account"]): AccountRef => ({
  id: account.id,
  username: account.username,
  acct: account.acct,
  displayName: account.display_name,
  avatar: account.avatar,
  emojis: toCustomEmojis(account.emojis),
});

const toPreviewCard = (card: NonNullable<StatusPayload["card"]>): PreviewCard => ({
  kind: PreviewCard.fromApi(card.type),
  url: card.url,
  title: card.title,
  description: card.description,
  providerName: card.provider_name,
  providerUrl: card.provider_url,
  image: card.image ?? null,
  blurhash: card.blurhash ?? null,
});

const toMediaAttachment = (
  media: NonNullable<StatusPayload["media_attachments"]>[number],
): MediaAttachment => ({
  kind: MediaAttachment.fromApi(media.type),
  id: media.id,
  url: media.url,
  previewUrl: media.preview_url ?? media.url,
  description: media.description ?? null,
});

const toOriginal = (payload: StatusPayload): OriginalStatus => {
  const nested = payload.reblog;
  const source = nested ?? payload;
  return Status.original({
    id: source.id,
    createdAt: source.created_at,
    content: source.content,
    spoilerText: source.spoiler_text ?? "",
    sensitive: source.sensitive ?? false,
    visibility: Visibility.fromApi(source.visibility),
    inReplyToId: source.in_reply_to_id ?? null,
    repliesCount: source.replies_count ?? 0,
    reblogsCount: source.reblogs_count ?? 0,
    favouritesCount: source.favourites_count ?? 0,
    favourited: source.favourited ?? false,
    reblogged: source.reblogged ?? false,
    bookmarked: source.bookmarked ?? false,
    muted: source.muted ?? false,
    account: toAccountRef(source.account),
    mediaAttachments: (source.media_attachments ?? []).map(toMediaAttachment),
    card: source.card ? toPreviewCard(source.card) : null,
    poll: source.poll ? toPoll(source.poll) : null,
    pinned: source.pinned ?? false,
    editedAt: source.edited_at ?? null,
    emojis: toCustomEmojis(source.emojis),
    quote: source.quote
      ? {
          state: source.quote.state,
          quotedStatus: source.quote.quoted_status
            ? {
                id: source.quote.quoted_status.id,
                content: source.quote.quoted_status.content,
                spoilerText: source.quote.quoted_status.spoiler_text ?? "",
                account: toAccountRef(source.quote.quoted_status.account),
                emojis: toCustomEmojis(source.quote.quoted_status.emojis),
              }
            : null,
        }
      : null,
  });
};

const toStatus = (payload: StatusPayload): Status => {
  if (!payload.reblog) {
    return toOriginal(payload);
  }
  return Status.boost({
    id: payload.id,
    createdAt: payload.created_at,
    account: toAccountRef(payload.account),
    original: toOriginal(payload.reblog),
  });
};

export const parseStatus = v.pipe(StatusPayloadApi, v.transform(toStatus));
export const parseStatusList = v.array(parseStatus);
export const parseStatusContext = v.pipe(
  v.object({ ancestors: parseStatusList, descendants: parseStatusList }),
  v.transform(
    (value): StatusContext => ({
      ancestors: value.ancestors,
      descendants: value.descendants,
    }),
  ),
);
