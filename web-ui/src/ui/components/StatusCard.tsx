import { useState } from "react";
import { AppLink } from "@/ui/lib/app-link";
import type { AccountRef } from "@/domain/account/account";
import type { AccountList } from "@/domain/lists/list";
import { MediaAttachment } from "@/domain/media/attachment";
import { AppRoute } from "@/domain/navigation/route";
import { StatusQuote } from "@/domain/status/quote";
import { Status } from "@/domain/status/status";
import { Visibility } from "@/domain/status/visibility";
import type { StatusTranslation } from "@/domain/status/translation";
import { mastodonErrorMessage } from "@/application/mastodon-error";
import { addListAccounts, fetchLists } from "@/infrastructure/api/lists";
import { translateStatus } from "@/infrastructure/api/status";
import {
  IconBookmark,
  IconBoost,
  IconHeart,
  IconMore,
  IconReply,
  IconThread,
} from "@/ui/components/icons";
import { LinkPreviewCard } from "@/ui/components/LinkPreviewCard";
import { MediaLightbox } from "@/ui/components/MediaLightbox";
import { PollCard } from "@/ui/components/PollCard";
import { StatusContent } from "@/ui/components/StatusContent";
import { EmojiText } from "@/ui/lib/custom-emoji";
import { useConfirm } from "@/ui/context/ConfirmContext";
import type { StatusActionHandlers } from "@/ui/components/useStatusActions";
import { formatDateTime, formatRelativeTime } from "@/ui/lib/time";

type StatusCardProps = Readonly<{
  status: Status;
  compact?: boolean;
  /** The focused status of a thread: full date, visibility and larger text. */
  detailed?: boolean;
}> &
  Partial<StatusActionHandlers>;

const AccountHeader = ({
  account,
  createdAt,
  editedAt,
  pinned,
}: Readonly<{
  account: AccountRef;
  createdAt: string;
  editedAt: string | null;
  pinned: boolean;
}>) => (
  <div className="status-card-header">
    <img className="status-avatar" src={account.avatar} alt="" loading="lazy" />
    <div className="status-card-meta">
      <AppLink className="status-display-name" to={AppRoute.account(account.id)}>
        {account.displayName ? (
          <EmojiText text={account.displayName} emojis={account.emojis} />
        ) : (
          account.username
        )}
      </AppLink>
      <span className="status-acct">@{account.acct}</span>
      <span className="status-time">· {formatRelativeTime(createdAt)}</span>
      {editedAt ? <span className="status-time">· 編集済み</span> : null}
      {pinned ? <span className="status-time">· ピン留め</span> : null}
    </div>
  </div>
);

export const StatusCard = ({
  status,
  selfAccountId = null,
  onFavourite,
  onReblog,
  onBookmark,
  onReply,
  onDelete,
  onMute,
  onBlock,
  onReport,
  onVotePoll,
  onPin,
  onQuote,
  onEdit,
  onHistory,
  onMuteConversation,
  compact = false,
  detailed = false,
}: StatusCardProps) => {
  const body = Status.displayBody(status);
  const boostedBy = Status.boostedBy(status);
  const card = Status.visibleCard(status);
  const quote = body.quote && StatusQuote.isVisible(body.quote) ? body.quote.quotedStatus : null;
  const isOwn = Boolean(selfAccountId && body.account.id === selfAccountId);
  const [contentRevealed, setContentRevealed] = useState(!body.spoilerText);
  const [mediaRevealed, setMediaRevealed] = useState(!body.sensitive);
  const [menuOpen, setMenuOpen] = useState(false);
  const [translation, setTranslation] = useState<StatusTranslation | null>(null);
  const [translating, setTranslating] = useState(false);
  const [lightboxIndex, setLightboxIndex] = useState<number | null>(null);
  const [lists, setLists] = useState<ReadonlyArray<AccountList> | null>(null);
  const [listBusyId, setListBusyId] = useState<string | null>(null);
  const [listMessage, setListMessage] = useState("");
  const { prompt, alert } = useConfirm();
  const showContent = contentRevealed || !body.spoilerText;
  const showMedia = mediaRevealed || !body.sensitive;
  const lightboxItems = body.mediaAttachments.filter(MediaAttachment.isLightboxable);

  const handleReport = async () => {
    const comment = await prompt("通報の理由（任意）", {
      title: "通報",
      confirmLabel: "送信",
    });
    if (comment === null) {
      return;
    }
    onReport?.(body, comment);
    setMenuOpen(false);
  };

  const handleTranslate = async () => {
    setMenuOpen(false);
    if (translation) {
      setTranslation(null);
      return;
    }
    setTranslating(true);
    const result = await translateStatus(body.id);
    setTranslating(false);
    if (result.isErr()) {
      await alert(mastodonErrorMessage(result.error), { title: "翻訳" });
      return;
    }
    setTranslation(result.value);
  };

  const handleCopyLink = async () => {
    const permalink = `${window.location.origin}${AppRoute.absoluteHref(AppRoute.status(body.id))}`;
    try {
      await navigator.clipboard.writeText(permalink);
      setMenuOpen(false);
    } catch {
      await prompt("リンクをコピーしてください", {
        title: "リンク",
        defaultValue: permalink,
        confirmLabel: "閉じる",
      });
    }
  };

  const handleOpenLists = async () => {
    setListMessage("");
    if (lists) {
      setLists(null);
      return;
    }
    const result = await fetchLists();
    if (result.isErr()) {
      setListMessage(mastodonErrorMessage(result.error));
      return;
    }
    setLists(result.value);
  };

  const handleAddToList = async (listId: string) => {
    setListBusyId(listId);
    setListMessage("");
    const result = await addListAccounts(listId, [body.account.id]);
    setListBusyId(null);
    if (result.isErr()) {
      setListMessage(mastodonErrorMessage(result.error));
      return;
    }
    setListMessage("リストに追加しました");
  };

  const openLightbox = (mediaId: string) => {
    const index = lightboxItems.findIndex((item) => item.id === mediaId);
    if (index >= 0) {
      setLightboxIndex(index);
    }
  };

  return (
    <article
      className={`status-card${compact ? " status-card-compact" : ""}${detailed ? " is-detailed" : ""}`}
      data-status-id={body.id}
    >
      {boostedBy ? (
        <p className="status-boost">
          <IconBoost className="status-boost-icon" width={14} height={14} />{" "}
          {boostedBy.displayName ? (
            <EmojiText text={boostedBy.displayName} emojis={boostedBy.emojis} />
          ) : (
            boostedBy.username
          )}{" "}
          がブースト
        </p>
      ) : null}
      <AccountHeader
        account={body.account}
        createdAt={body.createdAt}
        editedAt={body.editedAt}
        pinned={body.pinned}
      />
      {body.spoilerText ? (
        <button type="button" className="status-spoiler-toggle" onClick={() => setContentRevealed((v) => !v)}>
          {showContent ? (
            "警告を隠す"
          ) : (
            <>
              CW: <EmojiText text={body.spoilerText} emojis={body.emojis} />
            </>
          )}
        </button>
      ) : null}
      {showContent ? (
        <>
          <StatusContent html={translation?.content ?? body.content} emojis={body.emojis} />
          {translation ? (
            <p className="status-translation-meta app-muted">
              {translation.provider
                ? `${translation.provider} が翻訳（${translation.detectedSourceLanguage || "auto"} → ${translation.language || "ja"}）`
                : "翻訳済み"}
            </p>
          ) : null}
          {body.mediaAttachments.length > 0 && !showMedia ? (
            <button type="button" className="status-media-reveal" onClick={() => setMediaRevealed(true)}>
              センシティブなメディア（{body.mediaAttachments.length}件）を表示
            </button>
          ) : null}
          {body.mediaAttachments.length > 0 && showMedia ? (
            <div className="status-media-grid">
              {body.mediaAttachments.map((media) =>
                MediaAttachment.isLightboxable(media) ? (
                  <button
                    key={media.id}
                    type="button"
                    className={
                      MediaAttachment.isVisual(media)
                        ? "status-media-thumb"
                        : "status-media-link"
                    }
                    onClick={() => openLightbox(media.id)}
                  >
                    {MediaAttachment.isVisual(media) ? (
                      <img
                        src={media.previewUrl}
                        alt={media.description ?? MediaAttachment.label(media)}
                        loading="lazy"
                      />
                    ) : (
                      `${MediaAttachment.label(media)}を再生`
                    )}
                  </button>
                ) : (
                  <a
                    key={media.id}
                    className="status-media-link"
                    href={media.url}
                    target="_blank"
                    rel="noreferrer"
                  >
                    {MediaAttachment.label(media)} を開く
                  </a>
                ),
              )}
            </div>
          ) : null}
          {body.poll ? (
            <PollCard
              poll={body.poll}
              onVote={onVotePoll ? (choices) => onVotePoll(body, choices) : undefined}
            />
          ) : null}
          {card ? <LinkPreviewCard card={card} /> : null}
          {quote ? (
            <AppLink className="status-quote" to={AppRoute.status(quote.id)}>
              <span className="status-quote-acct">@{quote.account.acct}</span>
              {quote.spoilerText ? (
                <span className="app-muted">
                  CW: <EmojiText text={quote.spoilerText} emojis={quote.emojis} />
                </span>
              ) : (
                <StatusContent html={quote.content} emojis={quote.emojis} />
              )}
            </AppLink>
          ) : null}
        </>
      ) : null}
      {detailed ? (
        <p className="status-detail-meta">
          <time dateTime={body.createdAt}>{formatDateTime(body.createdAt)}</time>
          <span> · {Visibility.label(body.visibility)}</span>
          {body.editedAt ? <span> · {formatDateTime(body.editedAt)} に編集</span> : null}
        </p>
      ) : null}
      <footer className="status-actions">
        <span className="status-action-group">
          <button type="button" className="status-action" onClick={() => onReply?.(body)} aria-label="返信">
            <IconReply width={18} height={18} />
          </button>
          {body.repliesCount > 0 ? (
            <AppLink className="status-action-count" to={AppRoute.status(body.id)}>
              {body.repliesCount}
            </AppLink>
          ) : null}
        </span>
        <span className="status-action-group">
          <button
            type="button"
            className={`status-action${body.reblogged ? " is-active" : ""}`}
            onClick={() => onReblog?.(body)}
            aria-label="ブースト"
            aria-pressed={body.reblogged}
          >
            <IconBoost width={18} height={18} />
          </button>
          {body.reblogsCount > 0 ? (
            <AppLink className="status-action-count" to={AppRoute.statusRebloggedBy(body.id)}>
              {body.reblogsCount}
            </AppLink>
          ) : null}
        </span>
        <span className="status-action-group">
          <button
            type="button"
            className={`status-action${body.favourited ? " is-active" : ""}`}
            onClick={() => onFavourite?.(body)}
            aria-label="いいね"
            aria-pressed={body.favourited}
          >
            <IconHeart width={18} height={18} filled={body.favourited} />
          </button>
          {body.favouritesCount > 0 ? (
            <AppLink className="status-action-count" to={AppRoute.statusFavouritedBy(body.id)}>
              {body.favouritesCount}
            </AppLink>
          ) : null}
        </span>
        {onBookmark ? (
          <button
            type="button"
            className={`status-action${body.bookmarked ? " is-active" : ""}`}
            onClick={() => onBookmark(body)}
            aria-label="ブックマーク"
            aria-pressed={body.bookmarked}
          >
            <IconBookmark width={18} height={18} filled={body.bookmarked} />
          </button>
        ) : null}
        <AppLink className="status-action" to={AppRoute.status(body.id)} aria-label="スレッドを開く">
          <IconThread width={18} height={18} />
        </AppLink>
        <button
          type="button"
          className={`status-action${menuOpen ? " is-active" : ""}`}
          aria-label="その他"
          aria-expanded={menuOpen}
          onClick={() => setMenuOpen((current) => !current)}
        >
          <IconMore width={18} height={18} />
        </button>
      </footer>
      {menuOpen ? (
        <div className="status-menu">
          {onQuote ? (
            <button type="button" onClick={() => onQuote(body)}>
              引用
            </button>
          ) : null}
          <button type="button" onClick={() => void handleCopyLink()}>
            リンクをコピー
          </button>
          <AppLink className="status-menu-link" to={AppRoute.statusQuotes(body.id)} onClick={() => setMenuOpen(false)}>
            引用一覧
          </AppLink>
          {onMuteConversation ? (
            <button type="button" onClick={() => onMuteConversation(body)}>
              {body.muted ? "会話のミュートを解除" : "会話をミュート"}
            </button>
          ) : null}
          {!isOwn ? (
            <button type="button" onClick={() => void handleOpenLists()}>
              {lists ? "リストを閉じる" : "リストに追加"}
            </button>
          ) : null}
          {lists ? (
            <div className="status-menu-lists">
              {lists.length === 0 ? <p className="app-muted">リストはまだありません。</p> : null}
              {lists.map((list) => (
                <button
                  key={list.id}
                  type="button"
                  disabled={listBusyId === list.id}
                  onClick={() => void handleAddToList(list.id)}
                >
                  {listBusyId === list.id ? "追加中…" : list.title}
                </button>
              ))}
              {listMessage ? <p className="app-muted">{listMessage}</p> : null}
            </div>
          ) : null}
          <button type="button" onClick={() => void handleTranslate()} disabled={translating}>
            {translation ? "原文を表示" : translating ? "翻訳中…" : "翻訳"}
          </button>
          {body.editedAt && onHistory ? (
            <button type="button" onClick={() => onHistory(body)}>
              編集履歴
            </button>
          ) : null}
          {isOwn && onEdit ? (
            <button type="button" onClick={() => onEdit(body)}>
              編集
            </button>
          ) : null}
          {isOwn && onPin ? (
            <button type="button" onClick={() => onPin(body)}>
              {body.pinned ? "ピン留めを外す" : "ピン留め"}
            </button>
          ) : null}
          {isOwn && onDelete ? (
            <button type="button" onClick={() => onDelete(body)}>
              削除
            </button>
          ) : null}
          {!isOwn && onMute ? (
            <button type="button" onClick={() => onMute(body)}>
              ミュート
            </button>
          ) : null}
          {!isOwn && onBlock ? (
            <button type="button" onClick={() => onBlock(body)}>
              ブロック
            </button>
          ) : null}
          {!isOwn && onReport ? (
            <button type="button" onClick={() => void handleReport()}>
              通報
            </button>
          ) : null}
        </div>
      ) : null}
      {lightboxIndex !== null ? (
        <MediaLightbox
          attachments={lightboxItems}
          index={lightboxIndex}
          onClose={() => setLightboxIndex(null)}
          onIndexChange={setLightboxIndex}
        />
      ) : null}
    </article>
  );
};
