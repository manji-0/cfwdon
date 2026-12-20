import { useEffect, useState } from "react";
import type { AccountProfile } from "@/domain/account/account";
import { Conversation } from "@/domain/conversations/conversation";
import { conversationTitle } from "@/domain/conversations/participants";
import { AppRoute } from "@/domain/navigation/route";
import { Status } from "@/domain/status/status";
import { fetchAccountProfile } from "@/infrastructure/api/account";
import { useSession } from "@/ui/context/SessionContext";
import { useUnreadMessages } from "@/ui/context/UnreadMessagesContext";
import { useViewCache } from "@/ui/context/ViewCacheContext";
import { AppLink } from "@/ui/lib/app-link";
import { EmojiText } from "@/ui/lib/custom-emoji";
import { htmlToPlainText } from "@/ui/lib/plain-text";
import { formatRelativeTime } from "@/ui/lib/time";

const RECENT_CONVERSATIONS = 5;

/** Right-hand column on wide screens: the signed-in account and recent direct messages. */
export const HomeAside = () => (
  <aside className="app-aside" aria-label="サイドバー">
    <ProfileSummary />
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
