import { useCallback, useEffect, useState } from "react";
import type { Result } from "neverthrow";
import { AppLink } from "@/ui/lib/app-link";
import { mastodonErrorMessage } from "@/application/mastodon-error";
import type { AccountCredentials } from "@/domain/account/credentials";
import type { MastodonFetchError } from "@/domain/errors/http-error";
import type { AccountRef } from "@/domain/account/account";
import { AppRoute } from "@/domain/navigation/route";
import { FilterAction, FilterContext, FilterExpire, type FilterContext as FilterContextValue, type FilterExpirePreset, type KeywordFilter } from "@/domain/filters/filter";
import type { NotificationPolicy, NotificationPolicyAction } from "@/domain/settings/notification-policy";
import { NotificationPolicy as NotificationPolicyModel } from "@/domain/settings/notification-policy";
import { SessionState } from "@/domain/session/session";
import { Visibility } from "@/domain/status/visibility";
import { FeaturedTag } from "@/domain/tags/featured-tag";
import type { FollowedTag } from "@/domain/tags/followed-tag";
import { fetchAccountCredentials, updateAccountProfile } from "@/infrastructure/api/credentials";
import { blockDomain, fetchDomainBlocks, unblockDomain } from "@/infrastructure/api/domain-blocks";
import {
  createKeywordFilter,
  deleteKeywordFilter,
  fetchKeywordFilters,
  updateKeywordFilter,
} from "@/infrastructure/api/filters";
import { fetchBlockedAccounts, fetchMutedAccounts } from "@/infrastructure/api/moderation";
import { unmuteAccount, unblockAccount } from "@/infrastructure/api/relationship";
import {
  fetchNotificationPolicy,
  updateNotificationPolicy,
} from "@/infrastructure/api/notification-policy";
import { fetchAccountPreferences, updatePostingPreferences } from "@/infrastructure/api/settings";
import {
  featureTag,
  fetchFeaturedTagSuggestions,
  fetchFeaturedTags,
  fetchFollowedTags,
  unfeatureTag,
  unfollowTag,
} from "@/infrastructure/api/tags";
import { WebUiPhase } from "@/plan/phases";
import { AppShell } from "@/ui/components/AppShell";
import { LoadMoreFooter } from "@/ui/components/LoadMoreFooter";
import { MeBackLink } from "@/ui/components/MeHubNav";
import { useSession } from "@/ui/context/SessionContext";
import { usePwaInstall } from "@/ui/hooks/usePwaInstall";
import { appendUnique } from "@/domain/pagination";
import { TIMELINE_PAGE_LIMIT } from "@/ui/lib/pagination";
import { formatExpiry } from "@/ui/lib/time";

const SETTINGS_SECTIONS = [
  { id: "settings-account", label: "アカウント" },
  { id: "settings-posting", label: "投稿" },
  { id: "settings-notifications", label: "通知" },
  { id: "settings-filters", label: "フィルター" },
  { id: "settings-domains", label: "ドメイン" },
  { id: "settings-featured-tags", label: "注目タグ" },
  { id: "settings-followed-tags", label: "フォロー中のタグ" },
  { id: "settings-moderation", label: "ミュート・ブロック" },
  { id: "settings-install", label: "ホーム画面" },
  { id: "settings-session", label: "セッション" },
] as const;

/** Languages offered for the posting default; the saved value is kept even if it is not listed. */
const POSTING_LANGUAGES = ["ja", "en", "zh", "ko", "es", "fr", "de", "pt", "it", "ru"] as const;

const languageName = (code: string): string => {
  try {
    return new Intl.DisplayNames(["ja"], { type: "language" }).of(code) ?? code;
  } catch {
    return code;
  }
};

const POLICY_FIELDS = [
  { key: "forNotFollowing", label: "フォローしていないユーザー" },
  { key: "forNotFollowers", label: "フォロワーではないユーザー" },
  { key: "forNewAccounts", label: "新規アカウント" },
  { key: "forPrivateMentions", label: "非公開メンション" },
  { key: "forLimitedAccounts", label: "制限付きアカウント" },
] as const satisfies ReadonlyArray<{
  key: keyof NotificationPolicy;
  label: string;
}>;

const QUOTE_POLICY_OPTIONS = [
  { value: "public", label: "誰でも" },
  { value: "followers", label: "フォロワーのみ" },
  { value: "nobody", label: "許可しない" },
] as const;

const VISIBILITY_OPTIONS = [
  Visibility.public(),
  Visibility.unlisted(),
  Visibility.private(),
  Visibility.direct(),
] as const;

const ModerationAccountRow = ({
  account,
  actionLabel,
  onAction,
  disabled,
}: Readonly<{
  account: AccountRef;
  actionLabel: string;
  onAction: () => void;
  disabled: boolean;
}>) => (
  <div className="account-row settings-moderation-row">
    <AppLink className="settings-moderation-link" to={AppRoute.account(account.id)}>
      <img className="status-avatar" src={account.avatar} alt="" loading="lazy" />
      <div className="account-row-meta">
        <span className="status-display-name">{account.displayName || account.username}</span>
        <span className="status-acct">@{account.acct}</span>
      </div>
    </AppLink>
    <button type="button" className="app-button app-button-secondary" onClick={onAction} disabled={disabled}>
      {actionLabel}
    </button>
  </div>
);

export const SettingsPage = () => {
  const { session, setSession, clearSession } = useSession();
  const { canInstall, installed, install } = usePwaInstall();

  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");

  const [credentials, setCredentials] = useState<AccountCredentials | null>(null);
  const [notificationPolicy, setNotificationPolicy] = useState<NotificationPolicy | null>(null);
  const [mutes, setMutes] = useState<ReadonlyArray<AccountRef>>([]);
  const [blocks, setBlocks] = useState<ReadonlyArray<AccountRef>>([]);
  const [filters, setFilters] = useState<ReadonlyArray<KeywordFilter>>([]);
  const [domainBlocks, setDomainBlocks] = useState<ReadonlyArray<string>>([]);
  const [followedTags, setFollowedTags] = useState<ReadonlyArray<FollowedTag>>([]);
  const [featuredTags, setFeaturedTags] = useState<ReadonlyArray<FeaturedTag>>([]);
  const [featuredSuggestions, setFeaturedSuggestions] = useState<ReadonlyArray<FeaturedTag>>([]);
  const [featuredName, setFeaturedName] = useState("");
  const [filterTitle, setFilterTitle] = useState("");
  const [filterKeywords, setFilterKeywords] = useState("");
  const [filterContexts, setFilterContexts] = useState<ReadonlyArray<FilterContextValue>>([
    ...FilterContext.values,
  ]);
  const [filterAction, setFilterAction] = useState(FilterAction.defaultValue());
  const [filterExpirePreset, setFilterExpirePreset] = useState<FilterExpirePreset>("never");
  const [editingFilterId, setEditingFilterId] = useState<string | null>(null);
  const [domainInput, setDomainInput] = useState("");
  // Server `Link` cursors; mutes/blocks page by an internal id, not the account id.
  const [mutesNextMaxId, setMutesNextMaxId] = useState<string | null>(null);
  const [blocksNextMaxId, setBlocksNextMaxId] = useState<string | null>(null);
  const mutesHasMore = mutesNextMaxId !== null;
  const blocksHasMore = blocksNextMaxId !== null;
  const [loadingMoreMutes, setLoadingMoreMutes] = useState(false);
  const [loadingMoreBlocks, setLoadingMoreBlocks] = useState(false);

  const [displayName, setDisplayName] = useState("");
  const [note, setNote] = useState("");
  const [defaultVisibility, setDefaultVisibility] = useState("public");
  const [defaultSensitive, setDefaultSensitive] = useState(false);
  const [defaultLanguage, setDefaultLanguage] = useState("");
  const [defaultQuotePolicy, setDefaultQuotePolicy] = useState("public");

  const [savingProfile, setSavingProfile] = useState(false);
  const [savingPosting, setSavingPosting] = useState(false);
  const [savingPolicy, setSavingPolicy] = useState(false);
  const [savingModeration, setSavingModeration] = useState(false);
  const [sectionMessage, setSectionMessage] = useState("");
  const [loadFailures, setLoadFailures] = useState<ReadonlyArray<string>>([]);

  const loadSettings = useCallback(async () => {
    const [
      credentialsResult,
      preferencesResult,
      policyResult,
      mutesResult,
      blocksResult,
      filtersResult,
      domainsResult,
      tagsResult,
      featuredResult,
      featuredSuggestionResult,
    ] = await Promise.all([
        fetchAccountCredentials(),
        fetchAccountPreferences(),
        fetchNotificationPolicy(),
        fetchMutedAccounts({ limit: TIMELINE_PAGE_LIMIT }),
        fetchBlockedAccounts({ limit: TIMELINE_PAGE_LIMIT }),
        fetchKeywordFilters(),
        fetchDomainBlocks(),
        fetchFollowedTags(),
        fetchFeaturedTags(),
        fetchFeaturedTagSuggestions(),
      ]);

    if (credentialsResult.isErr()) {
      throw new Error(mastodonErrorMessage(credentialsResult.error));
    }
    if (preferencesResult.isErr()) {
      throw new Error(mastodonErrorMessage(preferencesResult.error));
    }
    const failures: string[] = [];
    const settle = <T,>(label: string, result: Result<T, MastodonFetchError>, apply: (value: T) => void) => {
      if (result.isOk()) {
        apply(result.value);
      } else {
        failures.push(`${label}: ${mastodonErrorMessage(result.error)}`);
      }
    };

    setCredentials(credentialsResult.value);
    settle("通知ポリシー", policyResult, setNotificationPolicy);
    settle("ミュート", mutesResult, (value) => {
      setMutes(value.items);
      setMutesNextMaxId(value.nextMaxId);
    });
    settle("ブロック", blocksResult, (value) => {
      setBlocks(value.items);
      setBlocksNextMaxId(value.nextMaxId);
    });
    settle("キーワードフィルター", filtersResult, setFilters);
    settle("ドメインブロック", domainsResult, setDomainBlocks);
    settle("フォロー中のハッシュタグ", tagsResult, setFollowedTags);
    settle("注目のハッシュタグ", featuredResult, setFeaturedTags);
    settle("注目のハッシュタグ候補", featuredSuggestionResult, setFeaturedSuggestions);
    setLoadFailures(failures);

    setDisplayName(credentialsResult.value.displayName);
    setNote(credentialsResult.value.source.note);
    setDefaultVisibility(preferencesResult.value.defaultVisibility);
    setDefaultSensitive(preferencesResult.value.defaultSensitive);
    setDefaultLanguage(preferencesResult.value.defaultLanguage ?? "");
    setDefaultQuotePolicy(preferencesResult.value.defaultQuotePolicy);
  }, []);

  useEffect(() => {
    let active = true;
    setLoading(true);
    setError("");
    void loadSettings()
      .catch((loadError) => {
        if (active) {
          setError(loadError instanceof Error ? loadError.message : "設定の読み込みに失敗しました");
        }
      })
      .finally(() => {
        if (active) {
          setLoading(false);
        }
      });
    return () => {
      active = false;
    };
  }, [loadSettings]);

  const syncSessionAccount = (updated: AccountCredentials) => {
    if (session.kind !== "Authenticated") {
      return;
    }
    setSession(
      SessionState.updateAccount(session, {
        ...session.account,
        displayName: updated.displayName,
        avatar: updated.avatar,
      }),
    );
  };

  const handleSaveProfile = async () => {
    setSavingProfile(true);
    setSectionMessage("");
    try {
      const result = await updateAccountProfile({ displayName: displayName.trim(), note });
      if (result.isErr()) {
        throw new Error(mastodonErrorMessage(result.error));
      }
      setCredentials(result.value);
      syncSessionAccount(result.value);
      setSectionMessage("プロフィールを保存しました");
    } catch (saveError) {
      setSectionMessage(saveError instanceof Error ? saveError.message : "保存に失敗しました");
    } finally {
      setSavingProfile(false);
    }
  };

  const handleSavePosting = async () => {
    setSavingPosting(true);
    setSectionMessage("");
    try {
      const result = await updatePostingPreferences({
        defaultVisibility,
        defaultSensitive,
        defaultLanguage: defaultLanguage.trim() || null,
        defaultQuotePolicy,
      });
      if (result.isErr()) {
        throw new Error(mastodonErrorMessage(result.error));
      }
      setCredentials(result.value);
      setDefaultVisibility(result.value.source.privacy);
      setDefaultSensitive(result.value.source.sensitive);
      setDefaultLanguage(result.value.source.language ?? "");
      setDefaultQuotePolicy(result.value.source.quotePolicy);
      setSectionMessage("投稿設定を保存しました");
    } catch (saveError) {
      setSectionMessage(saveError instanceof Error ? saveError.message : "保存に失敗しました");
    } finally {
      setSavingPosting(false);
    }
  };

  const handlePolicyChange = async (
    field: keyof NotificationPolicy,
    value: NotificationPolicyAction,
  ) => {
    if (!notificationPolicy) {
      return;
    }
    setSavingPolicy(true);
    setSectionMessage("");
    const previous = notificationPolicy;
    setNotificationPolicy({ ...notificationPolicy, [field]: value });
    try {
      const result = await updateNotificationPolicy({ [field]: value });
      if (result.isErr()) {
        throw new Error(mastodonErrorMessage(result.error));
      }
      setNotificationPolicy(result.value);
      setSectionMessage("通知ポリシーを更新しました");
    } catch (saveError) {
      setNotificationPolicy(previous);
      setSectionMessage(saveError instanceof Error ? saveError.message : "更新に失敗しました");
    } finally {
      setSavingPolicy(false);
    }
  };

  const handleUnmute = async (accountId: string) => {
    setSavingModeration(true);
    setSectionMessage("");
    const result = await unmuteAccount(accountId);
    setSavingModeration(false);
    if (result.isErr()) {
      setSectionMessage(mastodonErrorMessage(result.error));
      return;
    }
    setMutes((current) => current.filter((account) => account.id !== accountId));
    setSectionMessage("ミュートを解除しました");
  };

  const handleUnblock = async (accountId: string) => {
    setSavingModeration(true);
    setSectionMessage("");
    const result = await unblockAccount(accountId);
    setSavingModeration(false);
    if (result.isErr()) {
      setSectionMessage(mastodonErrorMessage(result.error));
      return;
    }
    setBlocks((current) => current.filter((account) => account.id !== accountId));
    setSectionMessage("ブロックを解除しました");
  };

  const resetFilterForm = () => {
    setEditingFilterId(null);
    setFilterTitle("");
    setFilterKeywords("");
    setFilterContexts([...FilterContext.values]);
    setFilterAction(FilterAction.defaultValue());
    setFilterExpirePreset("never");
  };

  const handleSaveFilter = async () => {
    const title = filterTitle.trim();
    const keywords = filterKeywords
      .split(/[,\n]/)
      .map((keyword) => keyword.trim())
      .filter((keyword) => keyword.length > 0);
    if (!title || keywords.length === 0) {
      setSectionMessage("タイトルとキーワードを入力してください");
      return;
    }
    if (filterContexts.length === 0) {
      setSectionMessage("適用する場所を1つ以上選んでください");
      return;
    }
    setSavingModeration(true);
    const input = {
      title,
      context: filterContexts,
      keywords,
      filterAction,
      expiresIn: FilterExpire.seconds(filterExpirePreset),
    };
    const result = editingFilterId
      ? await updateKeywordFilter(editingFilterId, input)
      : await createKeywordFilter(input);
    setSavingModeration(false);
    if (result.isErr()) {
      setSectionMessage(mastodonErrorMessage(result.error));
      return;
    }
    setFilters((current) =>
      editingFilterId
        ? current.map((item) => (item.id === result.value.id ? result.value : item))
        : [result.value, ...current],
    );
    resetFilterForm();
    setSectionMessage(editingFilterId ? "フィルターを更新しました" : "フィルターを追加しました");
  };

  const handleEditFilter = (item: KeywordFilter) => {
    const contexts = FilterContext.fromApiList(item.context);
    setEditingFilterId(item.id);
    setFilterTitle(item.title);
    setFilterKeywords(item.keywords.map((keyword) => keyword.keyword).join(", "));
    setFilterContexts(contexts.length > 0 ? contexts : [...FilterContext.values]);
    setFilterAction(FilterAction.fromApi(item.filterAction));
    setFilterExpirePreset("keep");
  };

  const handleDeleteFilter = async (filterId: string) => {
    setSavingModeration(true);
    const result = await deleteKeywordFilter(filterId);
    setSavingModeration(false);
    if (result.isErr()) {
      setSectionMessage(mastodonErrorMessage(result.error));
      return;
    }
    setFilters((current) => current.filter((item) => item.id !== filterId));
    if (editingFilterId === filterId) {
      resetFilterForm();
    }
    setSectionMessage("フィルターを削除しました");
  };

  const handleLoadMoreMutes = async () => {
    if (!mutesNextMaxId || loadingMoreMutes) {
      return;
    }
    setLoadingMoreMutes(true);
    const result = await fetchMutedAccounts({ maxId: mutesNextMaxId, limit: TIMELINE_PAGE_LIMIT });
    setLoadingMoreMutes(false);
    if (result.isErr()) {
      setSectionMessage(mastodonErrorMessage(result.error));
      return;
    }
    setMutesNextMaxId(result.value.nextMaxId);
    setMutes((current) => appendUnique(current, result.value.items));
  };

  const handleLoadMoreBlocks = async () => {
    if (!blocksNextMaxId || loadingMoreBlocks) {
      return;
    }
    setLoadingMoreBlocks(true);
    const result = await fetchBlockedAccounts({
      maxId: blocksNextMaxId,
      limit: TIMELINE_PAGE_LIMIT,
    });
    setLoadingMoreBlocks(false);
    if (result.isErr()) {
      setSectionMessage(mastodonErrorMessage(result.error));
      return;
    }
    setBlocksNextMaxId(result.value.nextMaxId);
    setBlocks((current) => appendUnique(current, result.value.items));
  };

  const handleBlockDomain = async () => {
    const domain = domainInput.trim().toLowerCase();
    if (!domain) {
      return;
    }
    setSavingModeration(true);
    const result = await blockDomain(domain);
    setSavingModeration(false);
    if (result.isErr()) {
      setSectionMessage(mastodonErrorMessage(result.error));
      return;
    }
    setDomainBlocks((current) => (current.includes(domain) ? current : [domain, ...current]));
    setDomainInput("");
    setSectionMessage("ドメインをブロックしました");
  };

  const handleUnblockDomain = async (domain: string) => {
    setSavingModeration(true);
    const result = await unblockDomain(domain);
    setSavingModeration(false);
    if (result.isErr()) {
      setSectionMessage(mastodonErrorMessage(result.error));
      return;
    }
    setDomainBlocks((current) => current.filter((item) => item !== domain));
    setSectionMessage("ドメインブロックを解除しました");
  };

  const handleUnfollowTag = async (name: string) => {
    setSavingModeration(true);
    const result = await unfollowTag(name);
    setSavingModeration(false);
    if (result.isErr()) {
      setSectionMessage(mastodonErrorMessage(result.error));
      return;
    }
    setFollowedTags((current) => current.filter((tag) => tag.name !== name));
    setSectionMessage("ハッシュタグのフォローを解除しました");
  };

  const handleFeatureTag = async (name: string) => {
    const tagName = name.replace(/^#/, "").trim();
    if (!tagName) {
      setSectionMessage("ハッシュタグを入力してください");
      return;
    }
    if (!FeaturedTag.canAdd(featuredTags.length)) {
      setSectionMessage(`注目タグは${FeaturedTag.maxCount}個までです`);
      return;
    }
    setSavingModeration(true);
    const result = await featureTag(tagName);
    setSavingModeration(false);
    if (result.isErr()) {
      setSectionMessage(mastodonErrorMessage(result.error));
      return;
    }
    setFeaturedTags((current) =>
      current.some((tag) => tag.id === result.value.id) ? current : [...current, result.value],
    );
    setFeaturedSuggestions((current) => current.filter((tag) => tag.name !== result.value.name));
    setFeaturedName("");
    setSectionMessage("注目タグを追加しました");
  };

  const handleUnfeatureTag = async (tag: FeaturedTag) => {
    setSavingModeration(true);
    const result = await unfeatureTag(tag.id);
    setSavingModeration(false);
    if (result.isErr()) {
      setSectionMessage(mastodonErrorMessage(result.error));
      return;
    }
    setFeaturedTags((current) => current.filter((item) => item.id !== tag.id));
    setSectionMessage("注目タグを外しました");
  };

  const handleLogout = () => {
    clearSession();
    window.location.assign(AppRoute.logoutHref);
  };

  const languageOptions: ReadonlyArray<string> =
    defaultLanguage && !POSTING_LANGUAGES.some((code) => code === defaultLanguage)
      ? [...POSTING_LANGUAGES, defaultLanguage]
      : POSTING_LANGUAGES;

  return (
    <AppShell title="設定">
      <MeBackLink />
      <nav className="timeline-tabs app-scroll-row settings-toc" aria-label="設定の項目">
        {SETTINGS_SECTIONS.map((section) => (
          <button
            key={section.id}
            type="button"
            onClick={() =>
              document.getElementById(section.id)?.scrollIntoView({ behavior: "smooth", block: "start" })
            }
          >
            {section.label}
          </button>
        ))}
      </nav>
      {loading ? <div className="app-status">読み込み中…</div> : null}
      {error ? <p className="app-error">{error}</p> : null}
      {sectionMessage ? <p className="app-status">{sectionMessage}</p> : null}
      {!loading && loadFailures.length > 0 ? (
        <div className="app-error" role="alert">
          <p>一部の設定を読み込めませんでした。</p>
          <ul>
            {loadFailures.map((failure) => (
              <li key={failure}>{failure}</li>
            ))}
          </ul>
        </div>
      ) : null}

      {!loading && !error ? (
        <>
          <section id="settings-account" className="app-card settings-section" data-phase={WebUiPhase.settings}>
            <h2>アカウント</h2>
            <div className="settings-form">
              <label className="settings-field">
                <span>表示名</span>
                <input
                  value={displayName}
                  onChange={(event) => setDisplayName(event.target.value)}
                  disabled={savingProfile}
                />
              </label>
              <label className="settings-field">
                <span>自己紹介</span>
                <textarea
                  value={note}
                  onChange={(event) => setNote(event.target.value)}
                  rows={4}
                  disabled={savingProfile}
                />
              </label>
              <p className="app-muted">
                アイコンと背景画像は{" "}
                <AppLink to={AppRoute.profile()}>プロフィールページ</AppLink>
                から変更できます。
              </p>
              <button
                type="button"
                className="app-button"
                onClick={() => void handleSaveProfile()}
                disabled={savingProfile}
              >
                {savingProfile ? "保存中…" : "プロフィールを保存"}
              </button>
            </div>
          </section>

          <section id="settings-posting" className="app-card settings-section" data-phase={WebUiPhase.settings}>
            <h2>投稿の既定値</h2>
            <div className="settings-form">
              <label className="settings-field">
                <span>公開範囲</span>
                <select
                  value={defaultVisibility}
                  onChange={(event) => setDefaultVisibility(event.target.value)}
                  disabled={savingPosting}
                >
                  {VISIBILITY_OPTIONS.map((option) => (
                    <option key={option.kind} value={Visibility.toApi(option)}>
                      {Visibility.label(option)}
                    </option>
                  ))}
                </select>
              </label>
              <label className="settings-field settings-field-inline">
                <input
                  type="checkbox"
                  checked={defaultSensitive}
                  onChange={(event) => setDefaultSensitive(event.target.checked)}
                  disabled={savingPosting}
                />
                <span>デフォルトで CW を付ける</span>
              </label>
              <label className="settings-field">
                <span>言語</span>
                <select
                  value={defaultLanguage}
                  onChange={(event) => setDefaultLanguage(event.target.value)}
                  disabled={savingPosting}
                >
                  <option value="">指定しない</option>
                  {languageOptions.map((code) => (
                    <option key={code} value={code}>
                      {languageName(code)}（{code}）
                    </option>
                  ))}
                </select>
              </label>
              <label className="settings-field">
                <span>引用の許可</span>
                <select
                  value={defaultQuotePolicy}
                  onChange={(event) => setDefaultQuotePolicy(event.target.value)}
                  disabled={savingPosting}
                >
                  {QUOTE_POLICY_OPTIONS.map((option) => (
                    <option key={option.value} value={option.value}>
                      {option.label}
                    </option>
                  ))}
                </select>
              </label>
              <p className="app-muted">
                予約投稿の一覧は <AppLink to={AppRoute.scheduled()}>予約投稿</AppLink>{" "}
                から確認できます。
              </p>
              <button
                type="button"
                className="app-button"
                onClick={() => void handleSavePosting()}
                disabled={savingPosting}
              >
                {savingPosting ? "保存中…" : "投稿設定を保存"}
              </button>
            </div>
          </section>

          <section id="settings-notifications" className="app-card settings-section" data-phase={WebUiPhase.settings}>
            <h2>通知ポリシー</h2>
            <p className="app-muted">変更はすぐに保存されます。</p>
            <div className="settings-form">
              {notificationPolicy
                ? POLICY_FIELDS.map(({ key, label }) => (
                    <label key={key} className="settings-field">
                      <span>{label}</span>
                      <select
                        value={notificationPolicy[key]}
                        onChange={(event) =>
                          void handlePolicyChange(key, event.target.value as NotificationPolicyAction)
                        }
                        disabled={savingPolicy}
                      >
                        {(["accept", "filter", "drop"] as const).map((action) => (
                          <option key={action} value={action}>
                            {NotificationPolicyModel.actionLabel(action)}
                          </option>
                        ))}
                      </select>
                    </label>
                  ))
                : null}
            </div>
          </section>

          <section id="settings-filters" className="app-card settings-section" data-phase={WebUiPhase.settings}>
            <h2>キーワードフィルター</h2>
            <div className="settings-form">
              <label className="settings-field">
                <span>タイトル</span>
                <input
                  value={filterTitle}
                  onChange={(event) => setFilterTitle(event.target.value)}
                  disabled={savingModeration}
                />
              </label>
              <label className="settings-field">
                <span>キーワード（カンマ区切り）</span>
                <input
                  value={filterKeywords}
                  onChange={(event) => setFilterKeywords(event.target.value)}
                  disabled={savingModeration}
                />
              </label>
              <fieldset className="settings-field">
                <legend>適用する場所</legend>
                <div className="settings-context-list">
                  {FilterContext.values.map((context) => (
                    <label key={context} className="settings-field-inline">
                      <input
                        type="checkbox"
                        checked={filterContexts.includes(context)}
                        onChange={() => setFilterContexts(FilterContext.toggle(filterContexts, context))}
                        disabled={savingModeration}
                      />
                      <span>{FilterContext.label(context)}</span>
                    </label>
                  ))}
                </div>
              </fieldset>
              <label className="settings-field">
                <span>動作</span>
                <select
                  value={filterAction}
                  onChange={(event) => setFilterAction(FilterAction.fromApi(event.target.value))}
                  disabled={savingModeration}
                >
                  {FilterAction.values.map((action) => (
                    <option key={action} value={action}>
                      {FilterAction.label(action)}
                    </option>
                  ))}
                </select>
              </label>
              <label className="settings-field">
                <span>期限</span>
                <select
                  value={filterExpirePreset}
                  onChange={(event) => setFilterExpirePreset(event.target.value as FilterExpirePreset)}
                  disabled={savingModeration}
                >
                  {(editingFilterId ? FilterExpire.editPresets : FilterExpire.createPresets).map(
                    (preset) => (
                      <option key={preset} value={preset}>
                        {FilterExpire.label(preset)}
                      </option>
                    ),
                  )}
                </select>
              </label>
              <div className="settings-filter-form-actions">
                <button
                  type="button"
                  className="app-button"
                  onClick={() => void handleSaveFilter()}
                  disabled={savingModeration}
                >
                  {editingFilterId ? "更新" : "追加"}
                </button>
                {editingFilterId ? (
                  <button
                    type="button"
                    className="app-button app-button-secondary"
                    onClick={resetFilterForm}
                    disabled={savingModeration}
                  >
                    キャンセル
                  </button>
                ) : null}
              </div>
            </div>
            {filters.length === 0 ? (
              <p className="app-muted">キーワードフィルターはありません</p>
            ) : (
              <div className="settings-account-list">
                {filters.map((item) => (
                  <div key={item.id} className="settings-moderation-row">
                    <div>
                      <strong>{item.title}</strong>
                      <p className="app-muted">
                        {FilterAction.label(item.filterAction)} ·{" "}
                        {item.context.map((context) => FilterContext.label(context)).join("、")}
                      </p>
                      <p className="app-muted">
                        {item.keywords.map((keyword) => keyword.keyword).join(", ")}
                      </p>
                      <p className="app-muted">{formatExpiry(item.expiresAt)}</p>
                    </div>
                    <div className="settings-filter-actions">
                      <button
                        type="button"
                        className="app-button app-button-secondary"
                        disabled={savingModeration}
                        onClick={() => handleEditFilter(item)}
                      >
                        編集
                      </button>
                      <button
                        type="button"
                        className="app-button app-button-secondary"
                        disabled={savingModeration}
                        onClick={() => void handleDeleteFilter(item.id)}
                      >
                        削除
                      </button>
                    </div>
                  </div>
                ))}
              </div>
            )}
          </section>

          <section id="settings-domains" className="app-card settings-section" data-phase={WebUiPhase.settings}>
            <h2>ドメインブロック</h2>
            <div className="settings-form">
              <label className="settings-field">
                <span>ドメイン</span>
                <input
                  value={domainInput}
                  onChange={(event) => setDomainInput(event.target.value)}
                  placeholder="example.com"
                  disabled={savingModeration}
                />
              </label>
              <button
                type="button"
                className="app-button"
                onClick={() => void handleBlockDomain()}
                disabled={savingModeration}
              >
                ブロック
              </button>
            </div>
            {domainBlocks.length === 0 ? (
              <p className="app-muted">ブロック中のドメインはありません</p>
            ) : (
              <div className="settings-account-list">
                {domainBlocks.map((domain) => (
                  <div key={domain} className="settings-moderation-row">
                    <span>{domain}</span>
                    <button
                      type="button"
                      className="app-button app-button-secondary"
                      disabled={savingModeration}
                      onClick={() => void handleUnblockDomain(domain)}
                    >
                      解除
                    </button>
                  </div>
                ))}
              </div>
            )}
          </section>

          <section id="settings-featured-tags" className="app-card settings-section" data-phase={WebUiPhase.settings}>
            <h2>注目タグ</h2>
            <div className="settings-form">
              <label className="settings-field">
                <span>ハッシュタグ</span>
                <input
                  value={featuredName}
                  onChange={(event) => setFeaturedName(event.target.value)}
                  placeholder="cfwdon"
                  disabled={savingModeration || !FeaturedTag.canAdd(featuredTags.length)}
                />
              </label>
              <button
                type="button"
                className="app-button"
                onClick={() => void handleFeatureTag(featuredName)}
                disabled={savingModeration || !FeaturedTag.canAdd(featuredTags.length)}
              >
                追加
              </button>
            </div>
            {featuredSuggestions.length > 0 ? (
              <div className="featured-tag-suggestions">
                {featuredSuggestions.map((tag) => (
                  <button
                    key={tag.id}
                    type="button"
                    className="app-button app-button-secondary"
                    disabled={savingModeration || !FeaturedTag.canAdd(featuredTags.length)}
                    onClick={() => void handleFeatureTag(tag.name)}
                  >
                    #{tag.name}
                  </button>
                ))}
              </div>
            ) : null}
            {featuredTags.length === 0 ? (
              <p className="app-muted">プロフィールに載せるハッシュタグはありません</p>
            ) : (
              <div className="settings-account-list">
                {featuredTags.map((tag) => (
                  <div key={tag.id} className="settings-moderation-row">
                    <AppLink to={AppRoute.tag(tag.name)}>
                      #{tag.name}
                      <span className="app-muted"> · {tag.statusesCount} 投稿</span>
                    </AppLink>
                    <button
                      type="button"
                      className="app-button app-button-secondary"
                      disabled={savingModeration}
                      onClick={() => void handleUnfeatureTag(tag)}
                    >
                      外す
                    </button>
                  </div>
                ))}
              </div>
            )}
          </section>

          <section id="settings-followed-tags" className="app-card settings-section" data-phase={WebUiPhase.settings}>
            <h2>フォロー中のハッシュタグ</h2>
            {followedTags.length === 0 ? (
              <p className="app-muted">フォロー中のハッシュタグはありません</p>
            ) : (
              <div className="settings-account-list">
                {followedTags.map((tag) => (
                  <div key={tag.id} className="settings-moderation-row">
                    <AppLink to={AppRoute.tag(tag.name)}>#{tag.name}</AppLink>
                    <button
                      type="button"
                      className="app-button app-button-secondary"
                      disabled={savingModeration}
                      onClick={() => void handleUnfollowTag(tag.name)}
                    >
                      解除
                    </button>
                  </div>
                ))}
              </div>
            )}
          </section>

          <section id="settings-moderation" className="app-card settings-section" data-phase={WebUiPhase.settings}>
            <h2>ミュートとブロック</h2>
            <div className="settings-moderation">
              <div>
                <h3>ミュート ({mutes.length})</h3>
                {mutes.length === 0 ? (
                  <p className="app-muted">ミュート中のアカウントはありません</p>
                ) : (
                  <div className="settings-account-list">
                    {mutes.map((account) => (
                      <ModerationAccountRow
                        key={account.id}
                        account={account}
                        actionLabel="解除"
                        disabled={savingModeration}
                        onAction={() => void handleUnmute(account.id)}
                      />
                    ))}
                  </div>
                )}
                <LoadMoreFooter
                  hasMore={mutesHasMore}
                  loading={loadingMoreMutes}
                  observeKey={mutes.length}
                  onLoadMore={() => void handleLoadMoreMutes()}
                />
              </div>
              <div>
                <h3>ブロック ({blocks.length})</h3>
                {blocks.length === 0 ? (
                  <p className="app-muted">ブロック中のアカウントはありません</p>
                ) : (
                  <div className="settings-account-list">
                    {blocks.map((account) => (
                      <ModerationAccountRow
                        key={account.id}
                        account={account}
                        actionLabel="解除"
                        disabled={savingModeration}
                        onAction={() => void handleUnblock(account.id)}
                      />
                    ))}
                  </div>
                )}
                <LoadMoreFooter
                  hasMore={blocksHasMore}
                  loading={loadingMoreBlocks}
                  observeKey={blocks.length}
                  onLoadMore={() => void handleLoadMoreBlocks()}
                />
              </div>
            </div>
          </section>

          <section id="settings-install" className="app-card settings-section" data-phase={WebUiPhase.settings}>
            <h2>ホーム画面</h2>
            {installed ? (
              <p className="app-muted">アプリとして起動しています。</p>
            ) : (
              <>
                <p className="app-muted">
                  ホーム画面に追加すると、ブラウザの枠なしで cfwdon を使えます。
                </p>
                {canInstall ? (
                  <button type="button" className="app-button" onClick={() => void install()}>
                    インストール
                  </button>
                ) : (
                  <p className="app-muted">
                    iPhone / iPad では共有ボタンから「ホーム画面に追加」を選んでください。
                  </p>
                )}
              </>
            )}
          </section>
        </>
      ) : null}

      {!loading ? (
        <section id="settings-session" className="app-card settings-section" data-phase={WebUiPhase.settings}>
          <h2>セッション</h2>
          {credentials ? (
            <p className="app-muted">
              ログイン中: @{credentials.acct}
              {session.kind === "Authenticated" ? ` (${session.account.instanceName})` : null}
            </p>
          ) : null}
          <button type="button" className="app-button app-button-secondary" onClick={handleLogout}>
            ログアウト
          </button>
        </section>
      ) : null}
    </AppShell>
  );
};
