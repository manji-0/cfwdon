<script lang="ts">
  import {
    createInvite,
    deleteInvite,
    fetchInvites,
    type AdminInvite,
    type InviteState,
  } from "../lib/api";
  import { confirmAction } from "../lib/confirm";
  import Time from "../lib/Time.svelte";

  const stateLabels: Record<InviteState, string> = {
    active: "未使用",
    used: "使用済み",
    expired: "期限切れ",
  };
  const expiryOptions: ReadonlyArray<{ label: string; value: string }> = [
    { label: "1日", value: "86400" },
    { label: "1週間", value: "604800" },
    { label: "30日", value: "2592000" },
  ];

  let invites: AdminInvite[] = [];
  let comment = "";
  let expiresIn = "604800";
  let loading = true;
  let error = "";
  let actionError = "";
  let notice = "";
  let saving = false;

  async function loadInvites() {
    loading = true;
    error = "";
    try {
      invites = await fetchInvites();
    } catch (err) {
      invites = [];
      error = err instanceof Error ? err.message : "failed to load invites";
    } finally {
      loading = false;
    }
  }

  async function submitInvite() {
    saving = true;
    actionError = "";
    notice = "";
    try {
      const invite = await createInvite({ comment: comment.trim(), expires_in: Number(expiresIn) });
      invites = [invite, ...invites];
      comment = "";
      notice = "招待リンクを作成しました。";
    } catch (err) {
      actionError = err instanceof Error ? err.message : "failed to create invite";
    } finally {
      saving = false;
    }
  }

  async function copyUrl(invite: AdminInvite) {
    actionError = "";
    notice = "";
    try {
      await navigator.clipboard.writeText(invite.url);
      notice = "リンクをコピーしました。";
    } catch {
      actionError = "コピーできませんでした。リンクを選択してコピーしてください。";
    }
  }

  async function removeInvite(invite: AdminInvite) {
    const active = invite.state === "active";
    const ok = await confirmAction(
      active
        ? "この招待を取り消しますか？リンクは使えなくなります。"
        : "この招待の記録を削除しますか？登録済みのアカウントには影響しません。",
      { title: "招待の削除", confirmLabel: active ? "取り消す" : "削除" },
    );
    if (!ok) {
      return;
    }
    actionError = "";
    notice = "";
    try {
      await deleteInvite(invite.id);
      invites = invites.filter((entry) => entry.id !== invite.id);
      notice = active ? "招待を取り消しました。" : "招待の記録を削除しました。";
    } catch (err) {
      actionError = err instanceof Error ? err.message : "failed to delete invite";
    }
  }

  loadInvites();
</script>

<section class="panel">
  <h2>招待</h2>
  <p class="muted">
    リンク 1 つにつき 1 人が登録できます。新規登録を閉じていても使え、登録した人は承認なしで利用を始められます。
    リンクを知っている人は誰でも使えるので、招待する相手だけに渡してください。
  </p>

  <form class="inline-form" on:submit|preventDefault={submitInvite}>
    <label class="field">
      メモ
      <input bind:value={comment} maxlength="420" placeholder="誰への招待か" autocomplete="off" />
    </label>
    <label class="field">
      有効期限
      <select bind:value={expiresIn}>
        {#each expiryOptions as option (option.value)}
          <option value={option.value}>{option.label}</option>
        {/each}
      </select>
    </label>
    <button class="btn btn-primary" type="submit" disabled={saving}>
      {saving ? "作成中…" : "招待リンクを作成"}
    </button>
  </form>

  {#if actionError}
    <p class="notice error" role="alert">{actionError}</p>
  {/if}
  {#if notice}
    <p class="notice ok" role="status">{notice}</p>
  {/if}

  {#if loading}
    <div class="loading">読み込み中…</div>
  {:else if error}
    <p class="notice error" role="alert">{error}</p>
  {:else if invites.length === 0}
    <div class="empty">招待はまだありません。</div>
  {:else}
    <div class="table-wrap">
      <table>
        <thead>
          <tr>
            <th>状態</th>
            <th>メモ</th>
            <th>リンク</th>
            <th>期限</th>
            <th>登録した人</th>
            <th><span class="visually-hidden">操作</span></th>
          </tr>
        </thead>
        <tbody>
          {#each invites as invite (invite.id)}
            <tr>
              <td>{stateLabels[invite.state] ?? invite.state}</td>
              <td>{invite.comment}</td>
              <td class="mono">{invite.state === "active" ? invite.url : ""}</td>
              <td><Time value={invite.expires_at} /></td>
              <td>
                {#if invite.used_by}
                  @{invite.used_by}
                {:else if invite.state === "used"}
                  （削除済み）
                {/if}
              </td>
              <td class="row-actions">
                {#if invite.state === "active"}
                  <button type="button" class="btn" on:click={() => copyUrl(invite)}>コピー</button>
                {/if}
                <button type="button" class="btn btn-danger" on:click={() => removeInvite(invite)}>
                  {invite.state === "active" ? "取り消す" : "削除"}
                </button>
              </td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
  {/if}
</section>
