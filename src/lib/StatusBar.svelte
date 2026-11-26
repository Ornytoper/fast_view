<script lang="ts">
  import { describeType, formatDate, formatSize } from "./format";
  import type { Entry } from "./types";

  let {
    entry,
    count,
  }: {
    entry: Entry | undefined;
    count: number;
  } = $props();
</script>

<footer class="statusbar">
  <span class="status-name" title={entry?.path ?? ""}>{entry?.name ?? "—"}</span>
  <span class="status-meta">{describeType(entry)}</span>
  {#if entry && !entry.isDir}
    <span class="status-meta">{formatSize(entry.size)}</span>
  {/if}
  <span class="status-meta">{formatDate(entry?.modifiedMs ?? null)}</span>
  <span class="status-count">{count} объектов</span>
</footer>
