import {
  forwardRef,
  useEffect,
  useImperativeHandle,
  useLayoutEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { mastodonErrorMessage } from "@/application/mastodon-error";
import type { CustomEmoji } from "@/domain/emoji/custom-emoji";
import { PollDraft } from "@/domain/status/poll";
import type { QuotedStatusPreview } from "@/domain/status/quote";
import { STATUS_MAX_CHARACTERS, StatusCharacters } from "@/domain/status/character-limit";
import { ScheduledAt } from "@/domain/status/scheduled";
import type { Visibility } from "@/domain/status/visibility";
import { Visibility as VisibilityModel } from "@/domain/status/visibility";
import { fetchCustomEmojis } from "@/infrastructure/api/emojis";
import { fetchAccountPreferences } from "@/infrastructure/api/settings";
import { updateMediaDescription, uploadMedia } from "@/infrastructure/api/media";
import { ComposerMediaButton, ComposerMediaList } from "@/ui/components/ComposerMediaPicker";
import {
  IconClock,
  IconClose,
  IconPoll,
  IconSmile,
  IconWarning,
} from "@/ui/components/icons";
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

  // Grow the text field with its content instead of scrolling inside a small box.
  useLayoutEffect(() => {
    const textarea = textareaRef.current;
    if (!textarea) {
      return;
    }
    textarea.style.height = "auto";
    textarea.style.height = `${textarea.scrollHeight + 2}px`;
  }, [text]);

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

  const busy = disabled || submitting;
  const submitText = submitting ? "送信中…" : scheduleEnabled ? "予約する" : submitLabel;

  return (
    <section className="app-composer" aria-label="新規投稿">
      <div className="composer-main">
        {account ? (
          <img className="status-avatar composer-avatar" src={account.avatar} alt="" />
        ) : null}
        <div className="composer-fields">
          {quotedPreview ? (
            <div className="composer-quote-preview">
              <p className="app-muted">引用: @{quotedPreview.account.acct}</p>
              <p>{quotedPreview.spoilerText || htmlToPlainText(quotedPreview.content)}</p>
            </div>
          ) : null}
          {lockVisibility ? null : (
            <select
              className="composer-visibility"
              aria-label="公開範囲"
              value={VisibilityModel.toApi(visibility)}
              onChange={(event) => setVisibility(VisibilityModel.fromApi(event.target.value))}
              disabled={busy}
            >
              {VISIBILITY_OPTIONS.map((option) => (
                <option key={option.kind} value={VisibilityModel.toApi(option)}>
                  {VisibilityModel.label(option)}
                </option>
              ))}
            </select>
          )}
          {showCw ? (
            <input
              className="composer-spoiler"
              aria-label="コンテンツ警告"
              value={spoilerText}
              onChange={(event) => setSpoilerText(event.target.value)}
              placeholder="コンテンツ警告（本文は折りたたまれます）"
              disabled={busy}
            />
          ) : null}
          <textarea
            ref={textareaRef}
            className="composer-text"
            value={text}
            onChange={(event) => setText(event.target.value)}
            onKeyDown={handleKeyDown}
            placeholder={placeholder}
            aria-label={placeholder}
            disabled={busy}
          />
          <ComposerMediaList
            attachments={mediaAttachments}
            disabled={busy}
            onRemove={handleRemoveMedia}
            onDescriptionChange={handleDescriptionChange}
            onDescriptionBlur={handleDescriptionBlur}
          />
          {pollEnabled ? (
            <div className="composer-panel composer-poll">
              {poll.options.map((option, index) => (
                <div key={index} className="composer-poll-option">
                  <input
                    value={option}
                    onChange={(event) =>
                      setPoll((current) => PollDraft.setOption(current, index, event.target.value))
                    }
                    placeholder={`選択肢 ${index + 1}`}
                    aria-label={`選択肢 ${index + 1}`}
                    disabled={busy}
                  />
                  {poll.options.length > PollDraft.minOptions ? (
                    <button
                      type="button"
                      className="composer-tool"
                      aria-label={`選択肢 ${index + 1} を削除`}
                      onClick={() => setPoll((current) => PollDraft.removeOption(current, index))}
                      disabled={busy}
                    >
                      <IconClose />
                    </button>
                  ) : null}
                </div>
              ))}
              <div className="composer-poll-meta">
                {poll.options.length < PollDraft.maxOptions ? (
                  <button
                    type="button"
                    className="composer-link-button"
                    onClick={() => setPoll((current) => PollDraft.addOption(current))}
                    disabled={busy}
                  >
                    ＋ 選択肢を追加
                  </button>
                ) : null}
                <select
                  aria-label="期限"
                  value={poll.expiresIn}
                  onChange={(event) =>
                    setPoll((current) => ({ ...current, expiresIn: Number(event.target.value) }))
                  }
                  disabled={busy}
                >
                  {POLL_EXPIRES.map((option) => (
                    <option key={option.value} value={option.value}>
                      期限 {option.label}
                    </option>
                  ))}
                </select>
                <label className="composer-check">
                  <input
                    type="checkbox"
                    checked={poll.multiple}
                    onChange={(event) =>
                      setPoll((current) => ({ ...current, multiple: event.target.checked }))
                    }
                    disabled={busy}
                  />
                  複数選択可
                </label>
              </div>
            </div>
          ) : null}
          {scheduleEnabled ? (
            <label className="composer-panel composer-schedule">
              <span className="app-muted">投稿時刻</span>
              <input
                type="datetime-local"
                value={scheduledLocal}
                min={ScheduledAt.minLocalValue()}
                onChange={(event) => setScheduledLocal(event.target.value)}
                disabled={busy}
              />
              {scheduleValid ? (
                <span className="app-muted">5分以上先を指定できます</span>
              ) : (
                <span className="app-error">予約は現在から5分以上先にしてください</span>
              )}
            </label>
          ) : null}
          {error ? <p className="app-error">{error}</p> : null}
        </div>
      </div>
      <div className="composer-toolbar">
        {emojiOpen && emojis.length > 0 ? (
          <div
            className="composer-emoji-picker"
            role="listbox"
            aria-label="カスタム絵文字"
            onKeyDown={(event) => {
              if (event.key === "Escape") {
                setEmojiOpen(false);
              }
            }}
          >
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
        <div className="composer-tools">
          <ComposerMediaButton
            attachmentCount={mediaAttachments.length}
            disabled={busy || pollEnabled}
            onSelectFiles={handleSelectFiles}
          />
          {allowPoll ? (
            <ComposerToggle
              label="アンケート"
              pressed={pollEnabled}
              disabled={busy || readyMediaIds.length > 0}
              onToggle={(next) => {
                setPollEnabled(next);
                if (next) {
                  clearMediaAttachments();
                }
              }}
            >
              <IconPoll />
            </ComposerToggle>
          ) : null}
          <ComposerToggle label="コンテンツ警告（CW）" pressed={showCw} disabled={busy} onToggle={setShowCw}>
            <IconWarning />
          </ComposerToggle>
          {emojis.length > 0 ? (
            <button
              type="button"
              className="composer-tool"
              aria-label="カスタム絵文字"
              title="カスタム絵文字"
              aria-expanded={emojiOpen}
              onClick={() => setEmojiOpen((current) => !current)}
              disabled={busy}
            >
              <IconSmile />
            </button>
          ) : null}
          {allowSchedule ? (
            <ComposerToggle label="予約投稿" pressed={scheduleEnabled} disabled={busy} onToggle={setScheduleEnabled}>
              <IconClock />
            </ComposerToggle>
          ) : null}
        </div>
        <div className="composer-submit">
          {text.length > 0 ? <CharacterGauge remaining={remaining} /> : null}
          <button
            type="button"
            className="app-button"
            title={`${modKeyLabel()}↵ で${submitLabel}`}
            onClick={() => void handleSubmit()}
            disabled={!canSubmit}
          >
            {submitText}
          </button>
        </div>
      </div>
    </section>
  );
});

type ComposerToggleProps = Readonly<{
  label: string;
  pressed: boolean;
  disabled?: boolean;
  onToggle: (next: boolean) => void;
  children: ReactNode;
}>;

/** An icon button that turns a composer option (poll, CW, schedule) on or off. */
const ComposerToggle = ({ label, pressed, disabled = false, onToggle, children }: ComposerToggleProps) => (
  <button
    type="button"
    className="composer-tool"
    aria-label={label}
    title={label}
    aria-pressed={pressed}
    onClick={() => onToggle(!pressed)}
    disabled={disabled}
  >
    {children}
  </button>
);

const GAUGE_RADIUS = 9;
const GAUGE_CIRCUMFERENCE = 2 * Math.PI * GAUGE_RADIUS;
/** Show the number only once the limit is close. */
const GAUGE_NUMBER_FROM = 50;

/** A ring that fills as the post nears the character limit. */
const CharacterGauge = ({ remaining }: Readonly<{ remaining: number }>) => {
  const used = Math.min(1, Math.max(0, 1 - remaining / STATUS_MAX_CHARACTERS));
  const state = remaining < 0 ? " is-over" : remaining <= GAUGE_NUMBER_FROM ? " is-low" : "";
  return (
    <span className={`composer-count${state}`} aria-live="polite" aria-label={`残り ${remaining} 文字`}>
      <svg viewBox="0 0 24 24" aria-hidden="true">
        <circle className="composer-count-track" cx="12" cy="12" r={GAUGE_RADIUS} />
        <circle
          className="composer-count-fill"
          cx="12"
          cy="12"
          r={GAUGE_RADIUS}
          strokeDasharray={GAUGE_CIRCUMFERENCE}
          strokeDashoffset={GAUGE_CIRCUMFERENCE * (1 - used)}
        />
      </svg>
      {remaining <= GAUGE_NUMBER_FROM ? <span>{remaining}</span> : null}
    </span>
  );
};
