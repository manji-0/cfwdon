import { useCallback } from "react";
import { useAppNavigate } from "@/ui/hooks/useAppNavigate";
import { mastodonErrorMessage } from "@/application/mastodon-error";
import { AppRoute } from "@/domain/navigation/route";
import { Status, type OriginalStatus } from "@/domain/status/status";
import { voteInPoll } from "@/infrastructure/api/poll";
import {
  blockAccount,
  muteAccount,
} from "@/infrastructure/api/relationship";
import { createReport } from "@/infrastructure/api/report";
import {
  bookmarkStatus,
  deleteStatus,
  favouriteStatus,
  muteConversation,
  pinStatus,
  reblogStatus,
  unbookmarkStatus,
  unfavouriteStatus,
  unmuteConversation,
  unpinStatus,
  unreblogStatus,
} from "@/infrastructure/api/status";
import { useCompose } from "@/ui/context/ComposeContext";
import { useConfirm } from "@/ui/context/ConfirmContext";
import { useToast } from "@/ui/context/ToastContext";

export type StatusActionHandlers = Readonly<{
  selfAccountId: string | null;
  onFavourite: (status: OriginalStatus) => void;
  onReblog: (status: OriginalStatus) => void;
  onBookmark: (status: OriginalStatus) => void;
  onReply: (status: OriginalStatus) => void;
  onDelete: (status: OriginalStatus) => void;
  onMute: (status: OriginalStatus) => void;
  onBlock: (status: OriginalStatus) => void;
  onReport: (status: OriginalStatus, comment: string) => void;
  onVotePoll: (status: OriginalStatus, choices: ReadonlyArray<number>) => void;
  onPin: (status: OriginalStatus) => void;
  onQuote: (status: OriginalStatus) => void;
  onEdit: (status: OriginalStatus) => void;
  onHistory: (status: OriginalStatus) => void;
  onMuteConversation: (status: OriginalStatus) => void;
}>;

export const useStatusActions = (options: {
  selfAccountId?: string | null;
  onReplace: (status: Status) => void;
  onRemove?: (statusId: string) => void;
  /** Defaults to an error toast so failures stay visible wherever the card is scrolled. */
  onError?: (message: string) => void;
}): StatusActionHandlers => {
  const navigate = useAppNavigate();
  const { openQuote, openEdit } = useCompose();
  const { confirm } = useConfirm();
  const toast = useToast();
  const selfAccountId = options.selfAccountId ?? null;
  const { onReplace, onRemove } = options;
  const onError = options.onError ?? toast.error;

  const handleFavourite = useCallback(
    async (status: OriginalStatus) => {
      const result = status.favourited
        ? await unfavouriteStatus(status.id)
        : await favouriteStatus(status.id);
      if (result.isErr()) {
        onError(mastodonErrorMessage(result.error));
        return;
      }
      onReplace(result.value);
    },
    [onError, onReplace],
  );

  const handleReblog = useCallback(
    async (status: OriginalStatus) => {
      const result = status.reblogged
        ? await unreblogStatus(status.id)
        : await reblogStatus(status.id);
      if (result.isErr()) {
        onError(mastodonErrorMessage(result.error));
        return;
      }
      onReplace(result.value);
    },
    [onError, onReplace],
  );

  const handleBookmark = useCallback(
    async (status: OriginalStatus) => {
      const result = status.bookmarked
        ? await unbookmarkStatus(status.id)
        : await bookmarkStatus(status.id);
      if (result.isErr()) {
        onError(mastodonErrorMessage(result.error));
        return;
      }
      onReplace(result.value);
    },
    [onError, onReplace],
  );

  const handleDelete = useCallback(
    async (status: OriginalStatus) => {
      const ok = await confirm("この投稿を削除しますか？", {
        title: "投稿の削除",
        confirmLabel: "削除",
        danger: true,
      });
      if (!ok) {
        return;
      }
      const result = await deleteStatus(status.id);
      if (result.isErr()) {
        onError(mastodonErrorMessage(result.error));
        return;
      }
      onRemove?.(status.id);
    },
    [confirm, onError, onRemove],
  );

  const handleMute = useCallback(
    async (status: OriginalStatus) => {
      const ok = await confirm(`@${status.account.acct} をミュートしますか？`, {
        title: "ミュート",
        confirmLabel: "ミュート",
      });
      if (!ok) {
        return;
      }
      const result = await muteAccount(status.account.id);
      if (result.isErr()) {
        onError(mastodonErrorMessage(result.error));
        return;
      }
      onRemove?.(status.id);
    },
    [confirm, onError, onRemove],
  );

  const handleBlock = useCallback(
    async (status: OriginalStatus) => {
      const ok = await confirm(`@${status.account.acct} をブロックしますか？`, {
        title: "ブロック",
        confirmLabel: "ブロック",
        danger: true,
      });
      if (!ok) {
        return;
      }
      const result = await blockAccount(status.account.id);
      if (result.isErr()) {
        onError(mastodonErrorMessage(result.error));
        return;
      }
      onRemove?.(status.id);
    },
    [confirm, onError, onRemove],
  );

  const handleReport = useCallback(
    async (status: OriginalStatus, comment: string) => {
      const result = await createReport({
        accountId: status.account.id,
        statusIds: [status.id],
        comment,
      });
      if (result.isErr()) {
        onError(mastodonErrorMessage(result.error));
        return;
      }
      toast.info("通報を送信しました");
    },
    [onError, toast],
  );

  const handleVotePoll = useCallback(
    async (status: OriginalStatus, choices: ReadonlyArray<number>) => {
      const poll = status.poll;
      if (!poll) {
        return;
      }
      const result = await voteInPoll(poll.id, choices);
      if (result.isErr()) {
        onError(mastodonErrorMessage(result.error));
        return;
      }
      onReplace(Status.withPoll(status, result.value));
    },
    [onError, onReplace],
  );

  const handlePin = useCallback(
    async (status: OriginalStatus) => {
      const result = status.pinned ? await unpinStatus(status.id) : await pinStatus(status.id);
      if (result.isErr()) {
        onError(mastodonErrorMessage(result.error));
        return;
      }
      onReplace(result.value);
    },
    [onError, onReplace],
  );

  const handleMuteConversation = useCallback(
    async (status: OriginalStatus) => {
      const result = status.muted
        ? await unmuteConversation(status.id)
        : await muteConversation(status.id);
      if (result.isErr()) {
        onError(mastodonErrorMessage(result.error));
        return;
      }
      onReplace(result.value);
    },
    [onError, onReplace],
  );

  return {
    selfAccountId,
    onFavourite: (status) => void handleFavourite(status),
    onReblog: (status) => void handleReblog(status),
    onBookmark: (status) => void handleBookmark(status),
    onReply: (status) => navigate(AppRoute.status(status.id)),
    onDelete: (status) => void handleDelete(status),
    onMute: (status) => void handleMute(status),
    onBlock: (status) => void handleBlock(status),
    onReport: (status, comment) => void handleReport(status, comment),
    onVotePoll: (status, choices) => void handleVotePoll(status, choices),
    onPin: (status) => void handlePin(status),
    onQuote: (status) =>
      openQuote({
        id: status.id,
        content: status.content,
        spoilerText: status.spoilerText,
        account: status.account,
        emojis: status.emojis,
      }),
    onEdit: (status) => openEdit(status.id),
    onHistory: (status) => navigate(AppRoute.statusHistory(status.id)),
    onMuteConversation: (status) => void handleMuteConversation(status),
  };
};
