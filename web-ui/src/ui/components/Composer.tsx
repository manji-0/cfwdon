import { forwardRef, useEffect, useImperativeHandle, useRef, useState } from "react";
import { mastodonErrorMessage } from "@/application/mastodon-error";
import type { CustomEmoji } from "@/domain/emoji/custom-emoji";
import { PollDraft } from "@/domain/status/poll";
import type { QuotedStatusPreview } from "@/domain/status/quote";
import { StatusCharacters } from "@/domain/status/character-limit";
import { ScheduledAt } from "@/domain/status/scheduled";
import type { Visibility } from "@/domain/status/visibility";
import { Visibility as VisibilityModel } from "@/domain/status/visibility";
import { fetchCustomEmojis } from "@/infrastructure/api/emojis";
import { fetchAccountPreferences } from "@/infrastructure/api/settings";
import { updateMediaDescription, uploadMedia } from "@/infrastructure/api/media";
import { ComposerMediaPicker } from "@/ui/components/ComposerMediaPicker";
import { ComposerMedia, type ComposerMediaItem } from "@/ui/composer/draft-media";
import { useSession } from "@/ui/context/SessionContext";
import { isSubmitShortcut, modKeyLabel } from "@/ui/lib/keyboard";
import { htmlToPlainText } from "@/ui/lib/plain-text";

const VISIBILITY_OPTIONS: ReadonlyArray<Visibility> = [
  VisibilityModel.public(),
  VisibilityModel.unlisted(),
  VisibilityModel.private(),
  VisibilityModel.direct(),
];

const POLL_EXPIRES = [
  { value: 3600, label: "1時間" },
  { value: 21_600, label: "6時間" },
  { value: 86_400, label: "1日" },
  { value: 259_200, label: "3日" },
  { value: 604_800, label: "7日" },
] as const;

export type ComposerSubmitInput = Readonly<{
  text: string;
  visibility: Visibility;
  spoilerText: string;
  sensitive: boolean;
  language: string | null;
  inReplyToId?: string;
  quotedStatusId?: string;
  mediaIds: ReadonlyArray<string>;
  poll: PollDraft | null;
  scheduledAt: string | null;
}>;

type ComposerProps = Readonly<{
  placeholder?: string;
  submitLabel?: string;
  initialVisibility?: Visibility;
  initialText?: string;
  initialSpoilerText?: string;
  lockVisibility?: boolean;
  applyPostingDefaults?: boolean;
  inReplyToId?: string;
  quotedStatusId?: string;
  quotedPreview?: QuotedStatusPreview | null;
  allowPoll?: boolean;
  allowSchedule?: boolean;
  disabled?: boolean;
  onCancel?: () => void;
  onSubmit: (input: ComposerSubmitInput) => Promise<void>;
}>;

export type ComposerHandle = Readonly<{
  focus: () => void;
  /** True when the draft differs from its initial state and closing would lose input. */
  isDirty: () => boolean;
}>;

export const Composer = forwardRef<ComposerHandle, ComposerProps>(function Composer(
  {
    placeholder = "いまどうしてる？",
    submitLabel = "投稿",
    initialVisibility = VisibilityModel.public(),
    initialText = "",
    initialSpoilerText = "",
    lockVisibility = false,
    applyPostingDefaults = true,
    inReplyToId,
    quotedStatusId,
    quotedPreview = null,
    allowPoll = true,
    allowSchedule = false,
    disabled = false,
    onCancel,
    onSubmit,
  },
  ref,
) {
  const { session } = useSession();
  const account = session.kind === "Authenticated" ? session.account : null;
  const textareaRef = useRef<HTMLTextAreaElement>(null);
  const [text, setText] = useState(initialText);
  const [visibility, setVisibility] = useState<Visibility>(initialVisibility);
  const [spoilerText, setSpoilerText] = useState(initialSpoilerText);
  const [showCw, setShowCw] = useState(initialSpoilerText.length > 0);
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState("");
  const [mediaAttachments, setMediaAttachments] = useState<ReadonlyArray<ComposerMediaItem>>([]);
  const [pollEnabled, setPollEnabled] = useState(false);
  const [poll, setPoll] = useState(PollDraft.empty);
  const [language, setLanguage] = useState<string | null>(null);
  const [scheduleEnabled, setScheduleEnabled] = useState(false);
  const [scheduledLocal, setScheduledLocal] = useState(() => ScheduledAt.defaultLocalValue());
  const [emojis, setEmojis] = useState<ReadonlyArray<CustomEmoji>>([]);
  const [emojiOpen, setEmojiOpen] = useState(false);
  const mediaAttachmentsRef = useRef(mediaAttachments);
  mediaAttachmentsRef.current = mediaAttachments;

  useImperativeHandle(
    ref,
    () => ({
      focus: () => {
        textareaRef.current?.focus();
      },
      isDirty: () =>
        text !== initialText ||
        (showCw ? spoilerText : "") !== initialSpoilerText ||
        mediaAttachments.length > 0 ||
        (pollEnabled && PollDraft.filledOptions(poll).length > 0),
    }),
    [text, initialText, showCw, spoilerText, initialSpoilerText, mediaAttachments, pollEnabled, poll],
  );

  useEffect(() => {
    setText(initialText);
    setSpoilerText(initialSpoilerText);
    setShowCw(initialSpoilerText.length > 0);
  }, [initialText, initialSpoilerText]);

  useEffect(() => {
    if (!applyPostingDefaults || lockVisibility) {
      return;
    }
    let active = true;
    void fetchAccountPreferences().then((result) => {
      if (!active || result.isErr()) {
        return;
      }
      setVisibility(VisibilityModel.fromApi(result.value.defaultVisibility));
      if (result.value.defaultSensitive && initialSpoilerText.length === 0) {
        setShowCw(true);
      }
      setLanguage(result.value.defaultLanguage);
    });
    return () => {
      active = false;
    };
  }, [applyPostingDefaults, lockVisibility, initialSpoilerText]);

  useEffect(() => {
    let active = true;
    void fetchCustomEmojis().then((result) => {
      if (active && result.isOk()) {
        setEmojis(result.value.filter((emoji) => emoji.visibleInPicker));
      }
    });
    return () => {
      active = false;
    };
  }, []);

  useEffect(
    () => () => {
      for (const attachment of mediaAttachmentsRef.current) {
        URL.revokeObjectURL(attachment.previewUrl);
      }
    },
    [],
  );

  const remaining = StatusCharacters.remaining(text);
  const readyMediaIds = ComposerMedia.readyIds(mediaAttachments);
  const pollReady = pollEnabled && PollDraft.isReady(poll);
  const scheduledAt = scheduleEnabled ? ScheduledAt.toRfc3339(scheduledLocal) : null;
  const scheduleValid = !scheduleEnabled || (scheduledAt !== null && ScheduledAt.isFarEnough(scheduledAt));
  const canSubmit =
    (text.trim().length > 0 || readyMediaIds.length > 0 || pollReady) &&
    (!pollEnabled || PollDraft.isReady(poll)) &&
    StatusCharacters.isWithinLimit(text) &&
    !ComposerMedia.hasUploading(mediaAttachments) &&
    scheduleValid &&
    !submitting &&
    !disabled;

  const queueUpload = (file: File, localId: string) => {
    void uploadMedia(file).then((result) => {
      setMediaAttachments((current) =>
        ComposerMedia.complete(
          current,
          localId,
          result.map((media) => media.id).mapErr(mastodonErrorMessage),
        ),
      );
    });
  };

  const handleSelectFiles = (files: ReadonlyArray<File>) => {
    const created = files.map((file) => {
      const item = ComposerMedia.uploading(
        ComposerMedia.createLocalId(),
        file,
        URL.createObjectURL(file),
      );
      queueUpload(file, item.localId);
      return item;
    });
    setMediaAttachments((current) => ComposerMedia.append(current, created));
  };

  const handleRemoveMedia = (localId: string) => {
    setMediaAttachments((current) => {
      const target = ComposerMedia.member(current, localId);
      if (target) {
        URL.revokeObjectURL(target.previewUrl);
      }
      return ComposerMedia.remove(current, localId);
    });
  };

  const handleDescriptionChange = (localId: string, description: string) => {
    setMediaAttachments((current) => ComposerMedia.setDescription(current, localId, description));
  };

  const handleDescriptionBlur = (localId: string) => {
    const item = ComposerMedia.member(mediaAttachments, localId);
    if (!item || item.kind !== "Ready") {
      return;
    }
    void updateMediaDescription(item.mediaId, item.description).then((result) => {
      if (result.isErr()) {
        setError(mastodonErrorMessage(result.error));
      }
    });
  };

  const insertEmoji = (shortcode: string) => {
    const insertion = `:${shortcode}:`;
    const textarea = textareaRef.current;
    if (!textarea) {
      setText((current) => `${current}${insertion}`);
      return;
    }
    const start = textarea.selectionStart;
    const end = textarea.selectionEnd;
    setText((current) => `${current.slice(0, start)}${insertion}${current.slice(end)}`);
    requestAnimationFrame(() => {
      const next = start + insertion.length;
      textarea.focus();
      textarea.setSelectionRange(next, next);
    });
    setEmojiOpen(false);
  };

  const clearMediaAttachments = () => {
    setMediaAttachments((current) => {
      for (const attachment of current) {
        URL.revokeObjectURL(attachment.previewUrl);
      }
      return [];
    });
  };

  const handleSubmit = async () => {
    if (!canSubmit) {
      return;
    }
    setSubmitting(true);
    setError("");
    try {
      await onSubmit({
        text: text.trim(),
        visibility,
        spoilerText: showCw ? spoilerText.trim() : "",
        sensitive: showCw,
        language,
        inReplyToId,
        quotedStatusId,
        mediaIds: pollEnabled ? [] : readyMediaIds,
        poll: pollEnabled && PollDraft.isReady(poll) ? { ...poll, options: PollDraft.filledOptions(poll) } : null,
        scheduledAt,
      });
      setText("");
      setSpoilerText("");
      setShowCw(false);
      setPollEnabled(false);
      setPoll(PollDraft.empty());
      setEmojiOpen(false);
      setScheduleEnabled(false);
      setScheduledLocal(ScheduledAt.defaultLocalValue());
      clearMediaAttachments();
    } catch (submitError) {
      setError(submitError instanceof Error ? submitError.message : "投稿に失敗しました");
    } finally {
      setSubmitting(false);
    }
  };

  const handleKeyDown = (event: React.KeyboardEvent<HTMLTextAreaElement>) => {
    if (isSubmitShortcut(event)) {
      event.preventDefault();
      void handleSubmit();
      return;
    }
    if (event.key === "Escape") {
      event.currentTarget.blur();
    }
  };

  return (
    <section className="app-composer" aria-label="新規投稿">
      <div className="composer-main">
        {account ? (
          <img
            className="status-avatar composer-avatar"
            src={account.avatar}
            alt=""
          />
        ) : null}
        <div className="composer-fields">
          {quotedPreview ? (
            <div className="composer-quote-preview">
              <p className="app-muted">引用: @{quotedPreview.account.acct}</p>
              <p>{quotedPreview.spoilerText || htmlToPlainText(quotedPreview.content)}</p>
            </div>
          ) : null}
          <textarea
            ref={textareaRef}
            value={text}
            onChange={(event) => setText(event.target.value)}
            onKeyDown={handleKeyDown}
            placeholder={placeholder}
            disabled={disabled || submitting}
          />
          <ComposerMediaPicker
            attachments={mediaAttachments}
            disabled={disabled || submitting || pollEnabled}
            onSelectFiles={handleSelectFiles}
            onRemove={handleRemoveMedia}
            onDescriptionChange={handleDescriptionChange}
            onDescriptionBlur={handleDescriptionBlur}
          />
          {pollEnabled ? (
            <div className="composer-poll">
              {poll.options.map((option, index) => (
                <div key={index} className="composer-poll-option">
                  <input
                    value={option}
                    onChange={(event) =>
                      setPoll((current) => PollDraft.setOption(current, index, event.target.value))
                    }
                    placeholder={`選択肢 ${index + 1}`}
                    disabled={disabled || submitting}
                  />
                  {poll.options.length > PollDraft.minOptions ? (
                    <button
                      type="button"
                      className="app-button app-button-secondary"
                      onClick={() => setPoll((current) => PollDraft.removeOption(current, index))}
                      disabled={disabled || submitting}
                    >
                      削除
                    </button>
                  ) : null}
                </div>
              ))}
              {poll.options.length < PollDraft.maxOptions ? (
                <button
                  type="button"
                  className="app-button app-button-secondary"
                  onClick={() => setPoll((current) => PollDraft.addOption(current))}
                  disabled={disabled || submitting}
                >
                  選択肢を追加
                </button>
              ) : null}
              <label className="composer-poll-meta">
                <span className="app-muted">期限</span>
                <select
                  value={poll.expiresIn}
                  onChange={(event) =>
                    setPoll((current) => ({ ...current, expiresIn: Number(event.target.value) }))
                  }
                  disabled={disabled || submitting}
                >
                  {POLL_EXPIRES.map((option) => (
                    <option key={option.value} value={option.value}>
                      {option.label}
                    </option>
                  ))}
                </select>
              </label>
              <label className="composer-cw">
                <input
                  type="checkbox"
                  checked={poll.multiple}
                  onChange={(event) =>
                    setPoll((current) => ({ ...current, multiple: event.target.checked }))
                  }
                  disabled={disabled || submitting}
                />
                複数選択可
              </label>
            </div>
          ) : null}
          {emojiOpen && emojis.length > 0 ? (
            <div className="composer-emoji-picker" role="listbox" aria-label="カスタム絵文字">
              {emojis.map((emoji) => (
                <button
                  key={emoji.shortcode}
                  type="button"
                  title={`:${emoji.shortcode}:`}
                  onClick={() => insertEmoji(emoji.shortcode)}
                >
                  <img src={emoji.url} alt={emoji.shortcode} />
                </button>
              ))}
            </div>
          ) : null}
          <div className="composer-toolbar">
            {lockVisibility ? null : (
              <label className="composer-visibility">
                <span className="app-muted">公開範囲</span>
                <select
                  value={VisibilityModel.toApi(visibility)}
                  onChange={(event) => setVisibility(VisibilityModel.fromApi(event.target.value))}
                  disabled={disabled || submitting}
                >
                  {VISIBILITY_OPTIONS.map((option) => (
                    <option key={option.kind} value={VisibilityModel.toApi(option)}>
                      {VisibilityModel.label(option)}
                    </option>
                  ))}
                </select>
              </label>
            )}
            <label className="composer-cw">
              <input
                type="checkbox"
                checked={showCw}
                onChange={(event) => setShowCw(event.target.checked)}
                disabled={disabled || submitting}
              />
              CW
            </label>
            {allowPoll ? (
              <label className="composer-cw">
                <input
                  type="checkbox"
                  checked={pollEnabled}
                  onChange={(event) => {
                    setPollEnabled(event.target.checked);
                    if (event.target.checked) {
                      clearMediaAttachments();
                    }
                  }}
                  disabled={disabled || submitting || readyMediaIds.length > 0}
                />
                アンケート
              </label>
            ) : null}
            {allowSchedule ? (
              <label className="composer-cw">
                <input
                  type="checkbox"
                  checked={scheduleEnabled}
                  onChange={(event) => setScheduleEnabled(event.target.checked)}
                  disabled={disabled || submitting}
                />
                予約
              </label>
            ) : null}
            {emojis.length > 0 ? (
              <button
                type="button"
                className="app-button app-button-secondary"
                onClick={() => setEmojiOpen((current) => !current)}
                disabled={disabled || submitting}
              >
                絵文字
              </button>
            ) : null}
            <span
              className={`composer-count${remaining < 20 ? " is-low" : ""}${remaining < 0 ? " is-over" : ""}`}
              aria-live="polite"
            >
              {remaining}
            </span>
            <span className="composer-shortcut-hint app-muted" aria-hidden="true">
              {modKeyLabel()}↵ で{submitLabel}
            </span>
            {onCancel ? (
              <button
                type="button"
                className="app-button app-button-secondary"
                onClick={onCancel}
                disabled={submitting}
              >
                キャンセル
              </button>
            ) : null}
            <button
              type="button"
              className="app-button"
              onClick={() => void handleSubmit()}
              disabled={!canSubmit}
            >
              {submitting ? "送信中…" : scheduleEnabled ? "予約する" : submitLabel}
            </button>
          </div>
          {scheduleEnabled ? (
            <label className="composer-schedule">
              <span className="app-muted">投稿時刻（5分以上先）</span>
              <input
                type="datetime-local"
                value={scheduledLocal}
                min={ScheduledAt.minLocalValue()}
                onChange={(event) => setScheduledLocal(event.target.value)}
                disabled={disabled || submitting}
              />
              {!scheduleValid ? (
                <span className="app-error">予約は現在から5分以上先にしてください</span>
              ) : null}
            </label>
          ) : null}
          {showCw ? (
            <input
              className="composer-spoiler"
              value={spoilerText}
              onChange={(event) => setSpoilerText(event.target.value)}
              placeholder="コンテンツ警告"
              disabled={disabled || submitting}
            />
          ) : null}
          {error ? <p className="app-error">{error}</p> : null}
        </div>
      </div>
    </section>
  );
});
