import type { CustomEmoji } from "@/domain/emoji/custom-emoji";
import { emojifyHtml } from "@/ui/lib/custom-emoji";
import { linkifyMentionsInHtml } from "@/ui/lib/linkify-mentions";

type StatusContentProps = Readonly<{
  html: string;
  emojis: ReadonlyArray<CustomEmoji>;
}>;

export const StatusContent = ({ html, emojis }: StatusContentProps) => (
  <div
    className="status-content"
    dangerouslySetInnerHTML={{ __html: emojifyHtml(linkifyMentionsInHtml(html), emojis) }}
  />
);
