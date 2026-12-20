import { useCallback, useEffect, useState, type ReactNode } from "react";
import type { AccountProfile } from "@/domain/account/account";
import { Conversation } from "@/domain/conversations/conversation";
import { conversationTitle } from "@/domain/conversations/participants";
import { AppRoute } from "@/domain/navigation/route";
import { Notification } from "@/domain/notification/notification";
import { Status } from "@/domain/status/status";
import { fetchAccountProfile } from "@/infrastructure/api/account";
import { fetchNotifications } from "@/infrastructure/api/notification";
import { StreamingUser } from "@/infrastructure/streaming/mastodon-stream";
import {
  IconBoost,
  IconBell,
  IconHeart,
  IconPen,
  IconPoll,
  IconReply,
  IconUser,
} from "@/ui/components/icons";
import { useUnreadNotifications } from "@/ui/context/UnreadNotificationsContext";
import { useForegroundCatchUp } from "@/ui/hooks/useForegroundCatchUp";
import { useSession } from "@/ui/context/SessionContext";
import { useUnreadMessages } from "@/ui/context/UnreadMessagesContext";
import { useViewCache } from "@/ui/context/ViewCacheContext";
import { AppLink } from "@/ui/lib/app-link";
import { EmojiText } from "@/ui/lib/custom-emoji";
import { htmlToPlainText } from "@/ui/lib/plain-text";
import { formatRelativeTime } from "@/ui/lib/time";

const RECENT_CONVERSATIONS = 5;
const RECENT_NOTIFICATIONS = 5;

/** Right-hand column on wide screens: the signed-in account and recent direct messages. */
export const HomeAside = () => (
  <aside className="app-aside" aria-label="サイドバー">
    <ProfileSummary />
    <RecentNotifications />
    <RecentConversations />
  </aside>
);

/** Counts and header come from the cached profile, or one fetch when the cache is empty. */
const useSelfProfile = (accountId: string | null): AccountProfile | null => {
  const cache = useViewCache();
  const [profile, setProfile] = useState<AccountProfile | null>(() => {
    if (!accountId) {
      return null;
    }
    const cached = cache.getProfile(accountId);
    return cached.kind === "Present" ? cached.value.profile : null;
  });

  useEffect(() => {
    if (!accountId || profile?.id === accountId) {
      return;
    }
    let active = true;
    void fetchAccountProfile(accountId).then((result) => {
      if (active && result.isOk()) {
        setProfile(result.value);
      }
    });
    return () => {
      active = false;
    };
  }, [accountId, profile?.id]);

  return profile;
};

const ProfileSummary = () => {
  const { session } = useSession();
  const account = session.kind === "Authenticated" ? session.account : null;
  const profile = useSelfProfile(account?.id ?? null);
  if (!account) {
    return null;
  }
  const displayName = profile?.displayName || account.displayName || account.username;
  const header = profile?.header && !profile.header.endsWith("/missing.png") ? profile.header : "";

  return (
    <section className="aside-card aside-profile">
      <AppLink to={AppRoute.profile()} className="aside-profile-link">
        <div
          className="aside-profile-header"
          style={header ? { backgroundImage: `url("${header}")` } : undefined}
        />
        <img className="aside-profile-avatar" src={account.avatar} alt="" />
        <div className="aside-profile-names">
          <span className="aside-profile-name">
            <EmojiText text={displayName} emojis={profile?.emojis ?? []} />
          </span>
          <span className="app-muted aside-profile-acct">@{account.acct}</span>
        </div>
      </AppLink>
      {profile ? (
        <dl className="aside-profile-stats">
          <div>
            <dt>投稿</dt>
            <dd>{profile.statusesCount.toLocaleString()}</dd>
          </div>
          <div>
            <dt>フォロー</dt>
            <dd>{profile.followingCount.toLocaleString()}</dd>
          </div>
          <div>
            <dt>フォロワー</dt>
            <dd>{profile.followersCount.toLocaleString()}</dd>
          </div>
        </dl>
      ) : null}
    </section>
  );
};

const RecentConversations = () => {
  const { conversations } = useUnreadMessages();
  const recent = conversations.slice(0, RECENT_CONVERSATIONS);

  return (
    <section className="aside-card aside-messages" aria-labelledby="aside-messages-title">
      <header className="aside-card-header">
        <h2 id="aside-messages-title">メッセージ</h2>
        <AppLink to={AppRoute.messages()} className="aside-more">
          すべて見る
        </AppLink>
      </header>
      {recent.length === 0 ? (
        <p className="app-muted aside-empty">ダイレクトメッセージはまだありません。</p>
      ) : (
        <ul className="aside-conversations">
          {recent.map((conversation) => {
            const lastStatus = conversation.lastStatus;
            const preview = lastStatus ? htmlToPlainText(Status.displayBody(lastStatus).content) : "";
            const unread = Conversation.isUnread(conversation);
            return (
              <li key={conversation.id}>
                <AppLink
                  to={AppRoute.conversation(conversation.id)}
                  className={`aside-conversation${unread ? " is-unread" : ""}`}
                >
                  {conversation.accounts[0] ? (
                    <img className="aside-conversation-avatar" src={conversation.accounts[0].avatar} alt="" loading="lazy" />
                  ) : (
                    <span className="aside-conversation-avatar conversation-avatar-fallback" />
                  )}
                  <span className="aside-conversation-body">
                    <span className="aside-conversation-top">
                      <span className="aside-conversation-title">
                        {conversationTitle(conversation.accounts)}
                      </span>
                      {lastStatus ? (
                        <span className="app-muted aside-conversation-time">
                          {formatRelativeTime(lastStatus.createdAt)}
                        </span>
                      ) : null}
                    </span>
                    <span className="app-muted aside-conversation-preview">
                      {unread ? <span className="aside-unread-dot" aria-label="未読" /> : null}
                      {preview || "最新の投稿がありません"}
                    </span>
                  </span>
                </AppLink>
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
};

const NOTIFICATION_ICON: Readonly<Record<Notification["kind"], () => ReactNode>> = {
  Mention: () => <IconReply />,
  Posted: () => <IconPen />,
  Reblog: () => <IconBoost />,
  Favourite: () => <IconHeart filled />,
  Poll: () => <IconPoll />,
  Update: () => <IconPen />,
  Follow: () => <IconUser />,
  FollowRequest: () => <IconUser />,
  Quote: () => <IconBoost />,
  QuotedUpdate: () => <IconPen />,
  Unknown: () => <IconBell />,
};

/** The latest notifications, kept current by the user stream. */
const useRecentNotifications = (): ReadonlyArray<Notification> => {
  const [items, setItems] = useState<ReadonlyArray<Notification>>([]);

  const refresh = useCallback(() => {
    void fetchNotifications({ limit: RECENT_NOTIFICATIONS }).then((result) => {
      if (result.isOk()) {
        setItems(result.value.slice(0, RECENT_NOTIFICATIONS));
      }
    });
  }, []);

  useEffect(refresh, [refresh]);
  useForegroundCatchUp(refresh);

  useEffect(() => {
    const subscription = StreamingUser.subscribe((event) => {
      if (event.kind === "Notification") {
        setItems((current) =>
          [event.notification, ...current.filter((item) => item.id !== event.notification.id)].slice(
            0,
            RECENT_NOTIFICATIONS,
          ),
        );
      } else if (event.kind === "NotificationsMerged") {
        refresh();
      }
    });
    return () => subscription.close();
  }, [refresh]);

  return items;
};

const RecentNotifications = () => {
  const items = useRecentNotifications();
  const { unreadCount } = useUnreadNotifications();

  return (
    <section className="aside-card" aria-labelledby="aside-notifications-title">
      <header className="aside-card-header">
        <h2 id="aside-notifications-title">
          通知
          {unreadCount > 0 ? (
            <span className="aside-count" aria-label={`未読 ${unreadCount} 件`}>
              {unreadCount}
            </span>
          ) : null}
        </h2>
        <AppLink to={AppRoute.notifications()} className="aside-more">
          すべて見る
        </AppLink>
      </header>
      {items.length === 0 ? (
        <p className="app-muted aside-empty">通知はまだありません。</p>
      ) : (
        <ul className="aside-conversations">
          {items.map((notification) => {
            const status = Notification.status(notification);
            const body = status ? Status.displayBody(status) : null;
            const preview = body ? body.spoilerText || htmlToPlainText(body.content) : "";
            return (
              <li key={notification.id}>
                <AppLink
                  to={body ? AppRoute.status(body.id) : AppRoute.account(notification.account.id)}
                  className="aside-conversation"
                >
                  <span className="aside-notification-avatar">
                    <img className="aside-conversation-avatar" src={notification.account.avatar} alt="" loading="lazy" />
                    <span className={`aside-notification-kind is-${notification.kind.toLowerCase()}`}>
                      {NOTIFICATION_ICON[notification.kind]()}
                    </span>
                  </span>
                  <span className="aside-conversation-body">
                    <span className="aside-conversation-top">
                      <span className="aside-conversation-title">
                        <EmojiText
                          text={notification.account.displayName || notification.account.username}
                          emojis={notification.account.emojis}
                        />
                      </span>
                      <span className="app-muted aside-conversation-time">
                        {formatRelativeTime(notification.createdAt)}
                      </span>
                    </span>
                    <span className="app-muted aside-conversation-preview">
                      <span className="aside-notification-kind-label">{Notification.kindLabel(notification)}</span>
                      {preview ? ` · ${preview}` : ""}
                    </span>
                  </span>
                </AppLink>
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
};
