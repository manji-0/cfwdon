import { createContext, useCallback, useContext, useEffect, useMemo, useState } from "react";
import type { ReactNode } from "react";
import type { Conversation } from "@/domain/conversations/conversation";
import { ConversationSet } from "@/domain/conversations/conversation-set";
import { Status } from "@/domain/status/status";
import { fetchConversations } from "@/infrastructure/api/conversations";
import { StreamingUser } from "@/infrastructure/streaming/mastodon-stream";
import { useForegroundCatchUp } from "@/ui/hooks/useForegroundCatchUp";

export type UnreadMessagesContextValue = Readonly<{
  unreadCount: number;
  /** The most recent conversations, newest first, as last fetched for the unread count. */
  conversations: ReadonlyArray<Conversation>;
  refreshUnreadCount: () => void;
  setUnreadCount: (count: number) => void;
}>;

const UnreadMessagesContext = createContext<UnreadMessagesContextValue | null>(null);

export const UnreadMessagesContextProvider = UnreadMessagesContext.Provider;

export const UnreadMessagesProvider = ({ children }: Readonly<{ children: ReactNode }>) => {
  const [unreadCount, setUnreadCount] = useState(0);
  const [conversations, setConversations] = useState<ReadonlyArray<Conversation>>([]);

  const refreshUnreadCount = useCallback(() => {
    void fetchConversations({ limit: 40 }).then((result) => {
      if (result.isOk()) {
        setConversations(result.value);
        setUnreadCount(ConversationSet.unreadCount(result.value));
      }
    });
  }, []);

  useEffect(() => {
    refreshUnreadCount();
  }, [refreshUnreadCount]);

  useForegroundCatchUp(refreshUnreadCount);

  useEffect(() => {
    const subscription = StreamingUser.subscribe((event) => {
      if (event.kind === "Conversation") {
        refreshUnreadCount();
        return;
      }
      if (event.kind === "Notification") {
        refreshUnreadCount();
        return;
      }
      if (event.kind === "Update" && Status.displayBody(event.status).visibility.kind === "Direct") {
        refreshUnreadCount();
      }
    });
    return () => subscription.close();
  }, [refreshUnreadCount]);

  const value = useMemo(
    () => ({
      unreadCount,
      conversations,
      refreshUnreadCount,
      setUnreadCount,
    }),
    [unreadCount, conversations, refreshUnreadCount],
  );

  return (
    <UnreadMessagesContext.Provider value={value}>{children}</UnreadMessagesContext.Provider>
  );
};

export const useUnreadMessages = (): UnreadMessagesContextValue => {
  const value = useContext(UnreadMessagesContext);
  if (!value) {
    throw new Error("useUnreadMessages must be used within UnreadMessagesProvider");
  }
  return value;
};
