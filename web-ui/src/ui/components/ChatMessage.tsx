import { AppRoute } from "@/domain/navigation/route";
import { Status } from "@/domain/status/status";
import { AppLink } from "@/ui/lib/app-link";
import { LinkPreviewCard } from "@/ui/components/LinkPreviewCard";
import { StatusContent } from "@/ui/components/StatusContent";
import { EmojiText } from "@/ui/lib/custom-emoji";
import { formatRelativeTime } from "@/ui/lib/time";

type ChatMessageProps = Readonly<{
  status: Status;
  isOwn: boolean;
}>;

export const ChatMessage = ({ status, isOwn }: ChatMessageProps) => {
  const body = Status.displayBody(status);
  const card = Status.visibleCard(status);

  return (
    <article className={`chat-row${isOwn ? " is-own" : ""}`}>
      {isOwn ? null : (
        <AppLink className="chat-author" to={AppRoute.account(body.account.id)}>
          <img className="status-avatar" src={body.account.avatar} alt="" loading="lazy" />
        </AppLink>
      )}
      <div className="chat-bubble">
        <div className="chat-meta">
          {isOwn ? null : (
            <AppLink className="status-display-name" to={AppRoute.account(body.account.id)}>
              {body.account.displayName ? (
                <EmojiText text={body.account.displayName} emojis={body.account.emojis} />
              ) : (
                body.account.username
              )}
            </AppLink>
          )}
          <span className="app-muted">{formatRelativeTime(body.createdAt)}</span>
        </div>
        {body.spoilerText ? (
          <p className="chat-cw">
            CW: <EmojiText text={body.spoilerText} emojis={body.emojis} />
          </p>
        ) : null}
        <StatusContent html={body.content} emojis={body.emojis} />
        {card ? <LinkPreviewCard card={card} /> : null}
      </div>
    </article>
  );
};
