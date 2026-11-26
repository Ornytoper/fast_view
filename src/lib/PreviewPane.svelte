<script lang="ts">
  import type { Entry, PreviewPayload } from "./types";

  let {
    entry,
    payload,
    loading,
    error,
  }: {
    entry: Entry | undefined;
    payload: PreviewPayload | null;
    loading: boolean;
    error: string | null;
  } = $props();

  function size(bytes: number): string {
    if (bytes < 1024) return `${bytes} B`;
    if (bytes < 1024 ** 2) return `${(bytes / 1024).toFixed(1)} KB`;
    return `${(bytes / 1024 ** 2).toFixed(1)} MB`;
  }
</script>

<section class="preview">
  <header>
    <span class="name">{entry?.name ?? "—"}</span>
    {#if entry && !entry.isDir}
      <span class="meta">{size(entry.size)}</span>
    {/if}
  </header>

  <div class="body">
    {#if loading}
      <p class="muted">Загрузка…</p>
    {:else if error}
      <p class="error">{error}</p>
    {:else if payload?.kind === "text"}
      <pre>{payload.text}{payload.truncated ? "\n\n… файл обрезан" : ""}</pre>
      <p class="meta">{payload.mime} · {payload.encoding}</p>
    {:else if payload?.kind === "image"}
      <img src={payload.url} alt={entry?.name ?? ""} />
    {:else if payload?.kind === "unsupported"}
      <p class="muted">{payload.reason}</p>
      <p class="meta">{payload.mime} · {size(payload.size)}</p>
    {:else if entry?.isDir}
      <p class="muted">Папка — превью появится на шаге 3</p>
    {:else}
      <p class="muted">Нет превью</p>
    {/if}
  </div>

  <footer>Space — закрыть · ↑↓ — выбор · Enter — открыть</footer>
</section>
