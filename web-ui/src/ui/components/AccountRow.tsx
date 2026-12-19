import type { AccountProfile } from "@/domain/account/account";
import { AppRoute } from "@/domain/navigation/route";
import { AppLink } from "@/ui/lib/app-link";
import { EmojiText, emojifyHtml } from "@/ui/lib/custom-emoji";

type AccountRowProps = Readonly<{
  account: AccountProfile;
  actionLabel?: string;
  onAction?: () => void;
  actionDisabled?: boolean;
}>;

export const AccountRow = ({
  account,
  actionLabel,
  onAction,
  actionDisabled = false,
}: AccountRowProps) => (
  <div className="account-row-wrap">
    <AppLink className="account-row" to={AppRoute.account(account.id)}>
      <img className="status-avatar" src={account.avatar} alt="" loading="lazy" />
      <div className="account-row-meta">
        <span className="status-display-name">
          {account.displayName ? (
            <EmojiText text={account.displayName} emojis={account.emojis} />
          ) : (
            account.username
          )}
        </span>
        <span className="status-acct">@{account.acct}</span>
        {account.note ? (
          <span
            className="account-row-note app-muted"
            dangerouslySetInnerHTML={{ __html: emojifyHtml(account.note, account.emojis) }}
          />
        ) : null}
      </div>
    </AppLink>
    {onAction && actionLabel ? (
      <button
        type="button"
        className="app-button app-button-secondary account-row-action"
        disabled={actionDisabled}
        onClick={onAction}
      >
        {actionLabel}
      </button>
    ) : null}
  </div>
);
