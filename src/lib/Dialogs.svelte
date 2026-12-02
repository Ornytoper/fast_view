<script lang="ts">
  import { t } from "#lib/i18n.ts";
  import type { Dialog, ExtractProgress } from "#lib/types.ts";

  let {
    dialog,
    busy,
    value = $bindable(""),
    error,
    progress,
    percent,
    passwordRequired,
    password = $bindable(""),
    passwordError,
    onclose,
    onsubmit,
    onkeydown,
    onopenExtractFolder,
    onrunExtractFolder,
    onbrowse,
    onrunExtract,
    onopenResult,
    onrunRename,
    onrunNewFolder,
    onrunDelete,
    onconfirmOpen,
  }: {
    dialog: Dialog;
    busy: boolean;
    value?: string;
    error: string | null;
    progress: ExtractProgress | null;
    percent: number | null;
    passwordRequired: boolean;
    password?: string;
    passwordError: string | null;
    onclose: () => void;
    onsubmit: () => void;
    onkeydown: (event: KeyboardEvent) => void;
    onopenExtractFolder: () => void;
    onrunExtractFolder: () => void;
    onbrowse: () => void;
    onrunExtract: () => void;
    onopenResult: () => void;
    onrunRename: () => void;
    onrunNewFolder: () => void;
    onrunDelete: () => void;
    onconfirmOpen: () => void;
  } = $props();

  let passwordInput = $state<HTMLInputElement | null>(null);
  $effect(() => {
    if (passwordRequired) passwordInput?.focus();
  });

  /// Поле имени в диалогах переименования/создания фокусируется сразу:
  /// имя можно набирать, не трогая мышь.
  let textInput = $state<HTMLInputElement | null>(null);
  $effect(() => {
    const kind = dialog?.kind;
    if (kind === "rename" || kind === "newFolder" || kind === "extractFolder") {
      requestAnimationFrame(() => {
        textInput?.focus();
        textInput?.select();
      });
    }
  });

  /// В диалоге удаления фокус сразу на «Удалить»: Enter подтверждает
  /// удаление, как в системных диалогах.
  let deleteButton = $state<HTMLButtonElement | null>(null);
  $effect(() => {
    if (dialog?.kind === "delete") {
      requestAnimationFrame(() => deleteButton?.focus());
    }
  });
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
    {#if dialog.kind === "extract"}
      <h3>{dialog.unity ? $t("unpackUnityTitle") : $t("extractTitle")}</h3>
      {#if dialog.result}
        <p>{$t("extracted", { files: dialog.result.files })}</p>
        <p class="meta extract-path">{dialog.result.dest}</p>
        <div class="actions">
          <button type="button" class="primary" onclick={onopenResult}>
            {$t("openExtracted")}
          </button>
          <button type="button" onclick={onclose}>{$t("close")}</button>
        </div>
      {:else}
        <p class="meta">{dialog.entry.name}</p>
        {#if dialog.unity}
          <p class="meta">{$t("unpackUnityHint")}</p>
        {/if}
        {#if busy}
          <div class="progress">
            <div
              class="progress-fill"
              class:indeterminate={percent === null}
              style={percent === null ? "" : `width: ${percent}%`}
            ></div>
          </div>
          <p class="meta progress-label">
            {#if !progress}
              {$t("extracting")}
            {:else}
              {#if percent !== null}{percent}% ·{" "}{/if}{$t(
                "filesProgress",
                {
                  done: progress.done_files,
                  total: progress.total_files,
                },
              )}
            {/if}
          </p>
        {/if}
        <label class="field"
          >{$t("extractTo")}
          <!-- Путь выбирается через «Обзор…»: ручной ввод исключён, чтобы
               нельзя было указать папку вне разрешённых корней. -->
          <input readonly title={$t("extractPathHint")} bind:value onkeydown={onkeydown} />
        </label>
        {#if passwordRequired}
          <p class="meta">{$t("passwordHint")}</p>
          <label class="field"
            >{$t("password")}
            <input
              type="password"
              bind:this={passwordInput}
              bind:value={password}
              onkeydown={onkeydown}
              autocomplete="off"
            />
          </label>
          {#if passwordError}
            <p class="error">{passwordError}</p>
          {/if}
        {/if}
        <div class="actions">
          <button
            type="button"
            disabled={busy}
            onclick={onopenExtractFolder}>{$t("createFolder")}</button
          >
          <button
            type="button"
            disabled={busy}
            onclick={onbrowse}>{$t("browse")}</button
          >
          <button
            type="button"
            class="primary"
            disabled={busy}
            onclick={onrunExtract}
          >
            {busy ? $t("extracting") : $t("extract")}
          </button>
          <button type="button" disabled={busy} onclick={onclose}>{$t("cancel")}</button>
        </div>
      {/if}
    {:else if dialog.kind === "extractFolder"}
      <h3>{$t("createFolder")}</h3>
      <p class="meta extract-path">{dialog.parent}</p>
      <label class="field"
        >{$t("newFolder")}
        <input bind:this={textInput} bind:value onkeydown={onkeydown} />
      </label>
      <div class="actions">
        <button
          type="button"
          class="primary"
          disabled={busy}
          onclick={onrunExtractFolder}
        >
          {$t("createFolder")}
        </button>
        <button type="button" onclick={onclose}>{$t("cancel")}</button>
      </div>
    {:else if dialog.kind === "rename"}
      <h3>{$t("rename")}</h3>
      <label class="field"
        >{$t("rename")}
        <input bind:this={textInput} bind:value onkeydown={onkeydown} />
      </label>
      <div class="actions">
        <button type="button" class="primary" disabled={busy} onclick={onrunRename}>
          {$t("save")}
        </button>
        <button type="button" onclick={onclose}>{$t("cancel")}</button>
      </div>
    {:else if dialog.kind === "newFolder"}
      <h3>{$t("newFolder")}</h3>
      <label class="field"
        >{$t("newFolder")}
        <input bind:this={textInput} bind:value onkeydown={onkeydown} />
      </label>
      <div class="actions">
        <button
          type="button"
          class="primary"
          disabled={busy}
          onclick={onrunNewFolder}
        >
          {$t("save")}
        </button>
        <button type="button" onclick={onclose}>{$t("cancel")}</button>
      </div>
    {:else if dialog.kind === "confirmOpen"}
      <h3>{$t("confirmOpenTitle")}</h3>
      <p>
        {$t("confirmOpenHint")} <strong>{dialog.entry.name}</strong>
      </p>
      <div class="actions">
        <button type="button" class="primary" onclick={onconfirmOpen}>
          {$t("open")}
        </button>
        <button type="button" onclick={onclose}>{$t("cancel")}</button>
      </div>
    {:else if dialog.kind === "delete"}
      {#if dialog.entries.length > 1}
        <h3>{$t("deleteTitleMany")}</h3>
        <p>{$t("deleteCount", { count: dialog.entries.length })} · {$t("deleteHint")}</p>
      {:else}
        <h3>{$t("deleteTitle", { name: dialog.entries[0]?.name ?? "" })}</h3>
        <p>{$t("deleteHint")}</p>
      {/if}
      <div class="actions">
        <button
          type="button"
          class="primary danger"
          disabled={busy}
          bind:this={deleteButton}
          onclick={onrunDelete}
        >
          {$t("delete")}
        </button>
        <button type="button" onclick={onclose}>{$t("cancel")}</button>
      </div>
    {/if}
    {#if error}
      <p class="error">{error}</p>
    {/if}
  </div>
</div>
