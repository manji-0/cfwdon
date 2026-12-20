import { type ResultAsync } from "neverthrow";
import type { Notification } from "@/domain/notification/notification";
import type { MastodonFetchError } from "@/domain/errors/http-error";
import {
  mastodonFetchJson,
  mastodonPostJson,
  pageParams,
} from "@/infrastructure/http/mastodon-fetch";
import { parseMastodon } from "@/infrastructure/mastodon/parse";
import { parseNotificationList } from "@/infrastructure/mastodon/parsers/notification";
import * as v from "valibot";

export type NotificationsQuery = Readonly<{
  maxId?: string;
  limit?: number;
  types?: ReadonlyArray<string>;
}>;

export const fetchNotifications = (
  query: NotificationsQuery = {},
): ResultAsync<ReadonlyArray<Notification>, MastodonFetchError> => {
  const params = pageParams(query);
  for (const typeName of query.types ?? []) {
    params.append("types[]", typeName);
  }
  return mastodonFetchJson(`/api/v1/notifications?${params}`).andThen((raw) =>
    parseMastodon(parseNotificationList, raw),
  );
};

const UnreadCountParser = v.object({ count: v.number() });

export const fetchUnreadNotificationCount = (): ResultAsync<number, MastodonFetchError> =>
  mastodonFetchJson("/api/v1/notifications/unread_count").andThen((raw) =>
    parseMastodon(UnreadCountParser, raw).map((value) => value.count),
  );

export const clearNotifications = (): ResultAsync<void, MastodonFetchError> =>
  mastodonPostJson("/api/v1/notifications/clear", {}).map(() => undefined);

export const dismissNotification = (notificationId: string): ResultAsync<void, MastodonFetchError> =>
  mastodonPostJson(
    `/api/v1/notifications/${encodeURIComponent(notificationId)}/dismiss`,
    {},
  ).map(() => undefined);
