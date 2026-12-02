<script lang="ts">
  import { t } from "#lib/i18n.ts";
  import { isExtractable, isUnity } from "#lib/list.ts";
  import type { Entry } from "#lib/types.ts";

  let {
    menu,
    entry,
    selectionCount,
    clipboard,
    onclose,
    onopen,
    onextract,
    onunpackunity,
    onopenExternal,
    onrename,
    oncopy,
    oncut,
    onpaste,
    ondelete,
    onnewFolder,
    selectedEntries,
  }: {
    menu: { index: number; x: number; y: number };
    /// null — меню по пустому месту: только вставка и новая папка.
    entry: Entry | null;
    selectionCount: number;
    clipboard: { paths: string[]; cut: boolean } | null;
    onclose: () => void;
    onopen: (entry: Entry) => void;
    onextract: (entry: Entry) => void;
    onunpackunity: (entry: Entry) => void;
    onopenExternal: (entry: Entry) => void;
    onrename: (entry: Entry) => void;
    oncopy: () => void;
    oncut: () => void;
    onpaste: () => void;
    ondelete: (entries: Entry[]) => void;
    onnewFolder: () => void;
    selectedEntries: Entry[];
  } = $props();

  /// На macOS модификатор — Cmd.
  const MOD = /Macintosh/.test(navigator.userAgent) ? "Cmd" : "Ctrl";

  /// Закрытие меню сбрасывает `entry` (родитель снимает компонент), поэтому
  /// действие получает запомненную ссылку, а не реактивный проп.
  function run(action: (entry: Entry) => void) {
    if (!entry) return;
    const target = entry;
    onclose();
    action(target);
  }

  function runAll(action: () => void) {
    onclose();
    action();
  }
</script>

<button
  type="button"
  class="menu-backdrop"
  aria-label={$t("close")}
  onclick={onclose}
  oncontextmenu={(event) => {
    event.preventDefault();
    onclose();
  }}
></button>
<div class="context-menu" role="menu" style={`left: ${menu.x}px; top: ${menu.y}px`}>
  {#if entry?.isDir && selectionCount <= 1}
    <button
      type="button"
      role="menuitem"
      onclick={() => run(onopen)}>{$t("open")}</button
    >
  {/if}
  {#if entry && isExtractable(entry) && selectionCount <= 1}
    <button
      type="button"
      role="menuitem"
      onclick={() => run(onextract)}>{$t("extract")}</button
    >
  {/if}
  {#if entry && isUnity(entry) && selectionCount <= 1}
    <button
      type="button"
      role="menuitem"
      onclick={() => run(onunpackunity)}>{$t("unpackUnity")}</button
    >
  {/if}
  {#if entry && !entry.isDir && selectionCount <= 1}
    <button
      type="button"
      role="menuitem"
      onclick={() => run(onopenExternal)}>{$t("openExternal")}</button
    >
  {/if}
  <div class="menu-sep"></div>
  {#if entry && selectionCount <= 1}
    <button
      type="button"
      role="menuitem"
      onclick={() => run(onrename)}>{$t("rename")} <kbd>F2</kbd></button
    >
  {/if}
  {#if entry}
    <button
      type="button"
      role="menuitem"
      onclick={() => runAll(oncopy)}>{$t("copy")} {selectionCount > 1 ? `(${selectionCount})` : ""} <kbd>{MOD}+C</kbd></button
    >
    <button
      type="button"
      role="menuitem"
      onclick={() => runAll(oncut)}>{$t("cut")} {selectionCount > 1 ? `(${selectionCount})` : ""} <kbd>{MOD}+X</kbd></button
    >
  {/if}
  {#if clipboard}
    <button
      type="button"
      role="menuitem"
      onclick={() => runAll(onpaste)}>{$t("paste")} <kbd>{MOD}+V</kbd></button
    >
  {/if}
  {#if entry}
    <button
      type="button"
      role="menuitem"
      onclick={() => run(() => ondelete(selectedEntries))}>{$t("delete")} {selectionCount > 1 ? `(${selectionCount})` : ""} <kbd>{MOD === "Cmd" ? `${MOD}+Del` : "Del"}</kbd></button
    >
  {/if}
  <div class="menu-sep"></div>
  <button
    type="button"
    role="menuitem"
    onclick={() => onnewFolder()}
    >{$t("newFolder")} <kbd>{MOD}+Shift+N</kbd></button
  >
</div>
