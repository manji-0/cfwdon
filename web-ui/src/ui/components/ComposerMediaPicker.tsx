import { useRef } from "react";
import { WebUiPhase } from "@/plan/phases";
import { ComposerMedia, type ComposerMediaItem } from "@/ui/composer/draft-media";
import { IconClose, IconImage } from "@/ui/components/icons";

type ComposerMediaButtonProps = Readonly<{
  attachmentCount: number;
  disabled?: boolean;
  onSelectFiles: (files: ReadonlyArray<File>) => void;
}>;

/** Toolbar button that opens the file chooser. */
export const ComposerMediaButton = ({
  attachmentCount,
  disabled = false,
  onSelectFiles,
}: ComposerMediaButtonProps) => {
  const fileInputRef = useRef<HTMLInputElement>(null);
  const atLimit = attachmentCount >= ComposerMedia.maxAttachments;
  const label = atLimit ? `添付は最大 ${ComposerMedia.maxAttachments} 件です` : "画像・動画を添付";

  return (
    <>
      <input
        ref={fileInputRef}
        type="file"
        accept={ComposerMedia.accept}
        multiple
        hidden
        onChange={(event) => {
          const files = Array.from(event.target.files ?? []);
          event.target.value = "";
          if (files.length > 0) {
            onSelectFiles(files);
          }
        }}
      />
      <button
        type="button"
        className="composer-tool"
        aria-label={label}
        title={label}
        disabled={disabled || atLimit}
        onClick={() => fileInputRef.current?.click()}
      >
        <IconImage />
      </button>
    </>
  );
};

type ComposerMediaListProps = Readonly<{
  attachments: ReadonlyArray<ComposerMediaItem>;
  disabled?: boolean;
  onRemove: (localId: string) => void;
  onDescriptionChange?: (localId: string, description: string) => void;
  onDescriptionBlur?: (localId: string) => void;
}>;

/** Thumbnails of the attached files, each with its alt text and a remove button. */
export const ComposerMediaList = ({
  attachments,
  disabled = false,
  onRemove,
  onDescriptionChange,
  onDescriptionBlur,
}: ComposerMediaListProps) =>
  attachments.length === 0 ? null : (
    <ul className="composer-media-list" data-phase={WebUiPhase.timelineMedia}>
      {attachments.map((attachment) => (
        <li key={attachment.localId} className="composer-media-item">
          <div className="composer-media-thumb">
            {attachment.file.type.startsWith("image/") ? (
              <img
                src={attachment.previewUrl}
                alt={attachment.kind === "Ready" ? attachment.description : ""}
              />
            ) : (
              <div className="composer-media-file">
                <span>{attachment.file.name}</span>
                <span className="app-muted">{attachment.file.type || "file"}</span>
              </div>
            )}
            <button
              type="button"
              className="composer-media-remove"
              aria-label={`${attachment.file.name} を削除`}
              onClick={() => onRemove(attachment.localId)}
              disabled={disabled || attachment.kind === "Uploading"}
            >
              <IconClose />
            </button>
          </div>
          {attachment.kind === "Uploading" ? (
            <span className="app-muted composer-media-status">アップロード中…</span>
          ) : null}
          {attachment.kind === "Failed" ? (
            <span className="app-error composer-media-status">{attachment.message}</span>
          ) : null}
          {attachment.kind === "Ready" ? (
            <input
              className="composer-media-alt"
              aria-label="代替テキスト"
              value={attachment.description}
              onChange={(event) => onDescriptionChange?.(attachment.localId, event.target.value)}
              onBlur={() => onDescriptionBlur?.(attachment.localId)}
              placeholder="画像の説明"
              disabled={disabled}
            />
          ) : null}
        </li>
      ))}
    </ul>
  );
