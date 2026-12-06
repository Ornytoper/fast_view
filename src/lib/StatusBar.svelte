<script lang="ts">
  import { onMount } from "svelte";
  import { getVersion } from "@tauri-apps/api/app";
  import { formatDate, formatSize, displayPath } from "./format";
  import { dateLocale, locale, t } from "./i18n";
  import type { Entry } from "./types";

  let {
    entry,
    count,
    selected = 0,
  }: {
    entry: Entry | undefined;
    count: number;
    selected?: number;
  } = $props();

  // Версия из tauri.conf.json: недоступна вне окна Tauri — молча пропускаем.
  let version = $state("");
  onMount(() => {
    getVersion()
      .then((value) => (version = value))
      .catch(() => {});
  });

  const typeLabel = $derived(
    !entry
      ? "—"
      : entry.isDir
        ? $t("folder")
        : entry.ext
          ? entry.ext.toUpperCase()
          : $t("file"),
  );
</script>

<footer class="statusbar">
  <span class="status-name" title={entry ? displayPath(entry.path) : ""}>
    {entry?.name ?? "—"}
  </span>
  <span class="status-meta">{typeLabel}</span>
  {#if entry && !entry.isDir}
    <span class="status-meta">{formatSize(entry.size)}</span>
  {/if}
  <span class="status-meta">{formatDate(entry?.modifiedMs ?? null, dateLocale($locale))}</span>
  {#if selected > 1}
    <span class="status-meta">{$t("selectedCount", { count: selected })}</span>
  {/if}
  <span class="status-count">{count} {$t("items")}</span>
  {#if version}
    <span class="status-version" title="fastview v{version}">v{version}</span>
  {/if}
</footer>
