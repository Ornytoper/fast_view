<script lang="ts">
  import { formatDate, formatSize } from "./format";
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
  <span class="status-name" title={entry?.path ?? ""}>{entry?.name ?? "—"}</span>
  <span class="status-meta">{typeLabel}</span>
  {#if entry && !entry.isDir}
    <span class="status-meta">{formatSize(entry.size)}</span>
  {/if}
  <span class="status-meta">{formatDate(entry?.modifiedMs ?? null, dateLocale($locale))}</span>
  {#if selected > 1}
    <span class="status-meta">{$t("selectedCount", { count: selected })}</span>
  {/if}
  <span class="status-count">{count} {$t("items")}</span>
</footer>
