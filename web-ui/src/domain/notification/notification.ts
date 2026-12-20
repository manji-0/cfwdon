import type { AccountRef } from "@/domain/account/account";
import type { Status } from "@/domain/status/status";

type NotificationMeta = Readonly<{
  id: string;
  groupKey: string;
  createdAt: string;
  account: AccountRef;
}>;

export type MentionNotification = NotificationMeta &
  Readonly<{
    kind: "Mention";
    status: Status;
  }>;

export type PostedNotification = NotificationMeta &
  Readonly<{
    kind: "Posted";
    status: Status;
  }>;

export type ReblogNotification = NotificationMeta &
  Readonly<{
    kind: "Reblog";
    status: Status;
  }>;

export type FavouriteNotification = NotificationMeta &
  Readonly<{
    kind: "Favourite";
    status: Status;
  }>;

export type PollNotification = NotificationMeta &
  Readonly<{
    kind: "Poll";
    status: Status;
  }>;

export type UpdateNotification = NotificationMeta &
  Readonly<{
    kind: "Update";
    status: Status;
  }>;

export type FollowNotification = NotificationMeta &
  Readonly<{
    kind: "Follow";
  }>;

export type FollowRequestNotification = NotificationMeta &
  Readonly<{
    kind: "FollowRequest";
  }>;

export type QuoteNotification = NotificationMeta &
  Readonly<{
    kind: "Quote";
    status: Status;
  }>;

export type QuotedUpdateNotification = NotificationMeta &
  Readonly<{
    kind: "QuotedUpdate";
    status: Status;
  }>;

export type UnknownNotification = NotificationMeta &
  Readonly<{
    kind: "Unknown";
    type: string;
    status: Status | null;
  }>;

export type Notification =
  | MentionNotification
  | PostedNotification
  | ReblogNotification
  | FavouriteNotification
  | PollNotification
  | UpdateNotification
  | FollowNotification
  | FollowRequestNotification
  | QuoteNotification
  | QuotedUpdateNotification
  | UnknownNotification;

export const Notification = {
  mention: (fields: NotificationMeta & Readonly<{ status: Status }>): MentionNotification => ({
    kind: "Mention",
    ...fields,
  }),

  posted: (fields: NotificationMeta & Readonly<{ status: Status }>): PostedNotification => ({
    kind: "Posted",
    ...fields,
  }),

  reblog: (fields: NotificationMeta & Readonly<{ status: Status }>): ReblogNotification => ({
    kind: "Reblog",
    ...fields,
  }),

  favourite: (fields: NotificationMeta & Readonly<{ status: Status }>): FavouriteNotification => ({
    kind: "Favourite",
    ...fields,
  }),

  poll: (fields: NotificationMeta & Readonly<{ status: Status }>): PollNotification => ({
    kind: "Poll",
    ...fields,
  }),

  update: (fields: NotificationMeta & Readonly<{ status: Status }>): UpdateNotification => ({
    kind: "Update",
    ...fields,
  }),

  follow: (fields: NotificationMeta): FollowNotification => ({
    kind: "Follow",
    ...fields,
  }),

  followRequest: (fields: NotificationMeta): FollowRequestNotification => ({
    kind: "FollowRequest",
    ...fields,
  }),

  quote: (fields: NotificationMeta & Readonly<{ status: Status }>): QuoteNotification => ({
    kind: "Quote",
    ...fields,
  }),

  quotedUpdate: (
    fields: NotificationMeta & Readonly<{ status: Status }>,
  ): QuotedUpdateNotification => ({
    kind: "QuotedUpdate",
    ...fields,
  }),

  unknown: (
    fields: NotificationMeta & Readonly<{ type: string; status: Status | null }>,
  ): UnknownNotification => ({
    kind: "Unknown",
    ...fields,
  }),

  status: (notification: Notification): Status | null => {
    switch (notification.kind) {
      case "Follow":
      case "FollowRequest":
        return null;
      case "Unknown":
        return notification.status;
      case "Mention":
      case "Posted":
      case "Reblog":
      case "Favourite":
      case "Poll":
      case "Update":
      case "Quote":
      case "QuotedUpdate":
        return notification.status;
    }
  },

  withStatus: (notification: Notification, status: Status): Notification => {
    switch (notification.kind) {
      case "Follow":
      case "FollowRequest":
        return notification;
      case "Unknown":
      case "Mention":
      case "Posted":
      case "Reblog":
      case "Favourite":
      case "Poll":
      case "Update":
      case "Quote":
      case "QuotedUpdate":
        return { ...notification, status };
    }
  },

  /**
   * Whether the notification is about a status the reader already knows (a
   * boost or favourite of their own post, or a poll they took part in ending),
   * so a short excerpt identifies it; mentions, posts and quotes bring new
   * content and show in full.
   */
  showsBriefStatus: (notification: Notification): boolean => {
    switch (notification.kind) {
      case "Reblog":
      case "Favourite":
      case "Poll":
        return true;
      case "Mention":
      case "Posted":
      case "Update":
      case "Quote":
      case "QuotedUpdate":
      case "Follow":
      case "FollowRequest":
      case "Unknown":
        return false;
    }
  },

  /** A short name for the kind of notification: "いいね". */
  kindLabel: (notification: Notification): string => {
    switch (notification.kind) {
      case "Mention":
        return "返信";
      case "Posted":
        return "投稿";
      case "Reblog":
        return "ブースト";
      case "Follow":
        return "フォロー";
      case "FollowRequest":
        return "フォローリクエスト";
      case "Favourite":
        return "いいね";
      case "Poll":
        return "投票終了";
      case "Update":
        return "編集";
      case "Quote":
        return "引用";
      case "QuotedUpdate":
        return "引用元の編集";
      case "Unknown":
        return "通知";
    }
  },

  /** What the account did, without its name: "が返信しました". */
  action: (notification: Notification): string => {
    switch (notification.kind) {
      case "Mention":
        return "が返信しました";
      case "Posted":
        return "が投稿しました";
      case "Reblog":
        return "がブーストしました";
      case "Follow":
        return "がフォローしました";
      case "FollowRequest":
        return "がフォローリクエストを送りました";
      case "Favourite":
        return "がいいねしました";
      case "Poll":
        return "の投票が終了しました";
      case "Update":
        return "が投稿を編集しました";
      case "Quote":
        return "が引用しました";
      case "QuotedUpdate":
        return "が引用元を編集しました";
      case "Unknown":
        return "から通知";
    }
  },

  label: (notification: Notification): string =>
    `${notification.account.displayName || notification.account.username} ${Notification.action(notification)}`,
} as const;
