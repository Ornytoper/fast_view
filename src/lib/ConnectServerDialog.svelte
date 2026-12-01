<script lang="ts">
  import { t } from "./i18n";

  type Props = {
    busy: boolean;
    error: string | null;
    initialUrl?: string;
    onclose: () => void;
    onsubmit: (
      url: string,
      username: string,
      domain: string,
      password: string,
      readOnly: boolean,
      insecure: boolean,
    ) => void;
  };

  let { busy, error, initialUrl = "", onclose, onsubmit }: Props = $props();

  let url = $state("");
  let username = $state("");
  let domain = $state("");
  let password = $state("");
  let readOnly = $state(false);
  let insecure = $state(false);

  // initialUrl приходит один раз при открытии диалога.
  let seeded = false;
  $effect(() => {
    if (!seeded && initialUrl) {
      seeded = true;
      url = initialUrl;
    }
  });

  /// Поле URL в фокусе сразу: можно вставить адрес и нажать Enter.
  let urlInput = $state<HTMLInputElement | null>(null);
  $effect(() => {
    requestAnimationFrame(() => {
      urlInput?.focus();
      urlInput?.select();
    });
  });

  function handleSubmit(event: Event) {
    event.preventDefault();
    if (!url.trim() || busy) return;
    onsubmit(url.trim(), username.trim(), domain.trim(), password, readOnly, insecure);
  }
</script>

<div
  class="modal-backdrop"
  role="presentation"
  onclick={() => {
    if (!busy) onclose();
  }}
>
  <div
    class="modal"
    role="dialog"
    aria-modal="true"
    tabindex="-1"
    onclick={(event) => event.stopPropagation()}
    onkeydown={(event) => {
      if (event.key === "Escape" && !busy) onclose();
    }}
  >
    <h3>{$t("connectServer")}</h3>
    <form onsubmit={handleSubmit}>
      <label class="field">
        URL
        <input
          bind:this={urlInput}
          bind:value={url}
          placeholder="smb://server/share"
          disabled={busy}
        />
      </label>
      <label class="field">
        {$t("username")}
        <input bind:value={username} disabled={busy} />
      </label>
      <label class="field">
        {$t("domain")}
        <input bind:value={domain} disabled={busy} />
      </label>
      <label class="field">
        {$t("password")}
        <input type="password" bind:value={password} disabled={busy} />
      </label>
      <label class="remember">
        <input type="checkbox" bind:checked={readOnly} disabled={busy} />
        {$t("readOnly")}
      </label>
      <label class="remember">
        <input type="checkbox" bind:checked={insecure} disabled={busy} />
        {$t("insecure")}
      </label>
      {#if error}
        <p class="error">{error}</p>
      {/if}
      <div class="actions">
        <button type="button" onclick={onclose} disabled={busy}>{$t("cancel")}</button>
        <button type="submit" class="primary" disabled={busy || !url.trim()}>
          {busy ? $t("connecting") : $t("connect")}
        </button>
      </div>
    </form>
  </div>
</div>
