<script lang="ts">
  import type {
    DiscoveredService,
    NetworkFavorite,
    NetworkShare,
  } from "./types";
  import { t } from "./i18n";

  type Props = {
    busy: boolean;
    error: string | null;
    initialUrl?: string;
    /** Список шар после обзора сервера; null — форма адреса/учётных данных. */
    shares: NetworkShare[] | null;
    favorites: NetworkFavorite[];
    /** Компьютеры, найденные в текущей сети (GVfs/network:///). */
    discovered: DiscoveredService[];
    discovering: boolean;
    discoverySupported: boolean;
    onrefresh: () => void;
    onclose: () => void;
    onback: () => void;
    onpickfavorite: (favorite: NetworkFavorite) => void;
    ondeletefavorite: (favorite: NetworkFavorite) => void;
    onsubmit: (
      url: string,
      username: string,
      domain: string,
      password: string,
      readOnly: boolean,
      insecure: boolean,
    ) => void;
  };

  let {
    busy,
    error,
    initialUrl = "",
    shares,
    favorites,
    discovered,
    discovering,
    discoverySupported,
    onrefresh,
    onclose,
    onback,
    onpickfavorite,
    ondeletefavorite,
    onsubmit,
  }: Props = $props();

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
    if (shares === null) {
      requestAnimationFrame(() => {
        urlInput?.focus();
        urlInput?.select();
      });
    }
  });

  function handleSubmit(event: Event) {
    event.preventDefault();
    if (!url.trim() || busy) return;
    onsubmit(url.trim(), username.trim(), domain.trim(), password, readOnly, insecure);
  }

  /// Клик по найденному компьютеру: как если бы адрес ввели вручную,
  /// с уже набранными учётными данными. Сервер без шары в пути покажет
  /// список доступных шар.
  function connectDiscovered(service: DiscoveredService) {
    if (busy) return;
    onsubmit(
      service.url,
      username.trim(),
      domain.trim(),
      password,
      readOnly,
      insecure,
    );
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
    {#if shares === null}
      <h3>{$t("connectServer")}</h3>
      {#if discoverySupported}
        <div class="fav-header network-header">
          <span>{$t("availableNetwork")}</span>
          <button
            type="button"
            class="net-refresh"
            title={$t("refreshNetwork")}
            aria-label={$t("refreshNetwork")}
            disabled={busy || discovering}
            onclick={onrefresh}>⟳</button
          >
        </div>
        {#if discovering}
          <p class="meta">{$t("searchingNetwork")}</p>
        {:else if discovered.length === 0}
          <p class="meta">{$t("noNetworkComputers")}</p>
        {:else}
          <div class="shares-list network-list">
            {#each discovered as service (service.url)}
              <button
                type="button"
                class="share-row"
                disabled={busy}
                onclick={() => connectDiscovered(service)}
              >
                <span class="share-name">{service.name}</span>
                <span class="share-url">{service.url}</span>
              </button>
            {/each}
          </div>
        {/if}
      {/if}
      {#if favorites.length > 0}
        <div class="fav-header">{$t("favorites")}</div>
        <div class="shares-list">
          {#each favorites as favorite (favorite.id)}
            <div class="share-row fav-row">
              <button
                type="button"
                class="fav-connect"
                disabled={busy}
                onclick={() => onpickfavorite(favorite)}
              >
                <span class="share-name">{favorite.displayName}</span>
                <span class="share-url">{favorite.url}</span>
              </button>
              <button
                type="button"
                class="fav-delete"
                title={$t("delete")}
                disabled={busy}
                onclick={() => ondeletefavorite(favorite)}
              >✕</button>
            </div>
          {/each}
        </div>
      {/if}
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
    {:else}
      <h3>{$t("sharesTitle")}</h3>
      {#if error}
        <p class="error">{error}</p>
      {/if}
      <div class="shares-list">
        {#each shares as share (share.url)}
          <button
            type="button"
            class="share-row"
            disabled={busy}
            onclick={() =>
              onsubmit(
                share.url,
                username.trim(),
                domain.trim(),
                password,
                readOnly,
                insecure,
              )}
          >
            <span class="share-name">{share.name}</span>
            <span class="share-url">{share.url}</span>
          </button>
        {/each}
      </div>
      <div class="actions">
        <button type="button" onclick={onback} disabled={busy}>{$t("backToAddress")}</button>
        <button type="button" onclick={onclose} disabled={busy}>{$t("cancel")}</button>
      </div>
    {/if}
  </div>
</div>
