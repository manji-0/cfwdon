import type { CustomEmoji } from "@/domain/emoji/custom-emoji";

export type StatusEdit = Readonly<{
  content: string;
  emojis: ReadonlyArray<CustomEmoji>;
  spoilerText: string;
  createdAt: string;
}>;
