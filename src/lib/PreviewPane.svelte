<script lang="ts">
  import { formatSize } from "./format";
  import type { Entry, PreviewState } from "./types";

  let {
    state,
    bodyEl = $bindable(null),
    onclose,
    onopen,
  }: {
    state: PreviewState;
    bodyEl?: HTMLElement | null;
    onclose: () => void;
    onopen: (entry: Entry) => void;
  } = $props();

  const entry = $derived(state.status === "closed" ? undefined : state.entry);

  function action(event: MouseEvent, run: () => void) {
    (event.currentTarget as HTMLElement).blur();
    run();
  }
</script>

<section class="preview">
  <header>
    <span class="name">{entry?.name ?? "—"}</span>
    {#if entry && !entry.isDir}
      <span class="meta">{formatSize(entry.size)}</span>
    {/if}
  </header>

  <div class="body" bind:this={bodyEl}>
    {#if state.status === "loading"}
      <p class="muted">Загрузка…</p>
    {:else if state.status === "error"}
      <p class="error">{state.message}</p>
    {:else if state.status === "confirm"}
      <div class="confirm">
        <p><strong>{state.entry.name}</strong> — бинарный файл.</p>
        <p class="meta">{state.payload.mime} · {formatSize(state.payload.size)}</p>
        <p class="muted">Превью для таких файлов появится на шаге 4.</p>
        <div class="actions">
          <button
            type="button"
            class="primary"
            onclick={(event) => action(event, () => onopen(state.entry))}
          >
            Открыть в системе
          </button>
          <button type="button" disabled title="Hex появится на шаге 4">Hex</button>
          <button type="button" onclick={(event) => action(event, onclose)}>Отмена</button>
        </div>
      </div>
    {:else if state.status === "open" && state.payload.kind === "text"}
      <pre>{state.payload.text}{state.payload.truncated ? "\n\n… файл обрезан" : ""}</pre>
      <p class="meta">{state.payload.mime} · {state.payload.encoding}</p>
    {:else if state.status === "open" && state.payload.kind === "image"}
      <img src={state.payload.url} alt={state.entry.name} />
    {:else if state.status === "open" && state.payload.kind === "unsupported"}
      <p class="muted">{state.payload.reason}</p>
      <p class="meta">{state.payload.mime} · {formatSize(state.payload.size)}</p>
    {/if}
  </div>

  <footer>Space — закрыть · ↑↓ — выбор · PgUp/PgDn — прокрутка · Enter — открыть</footer>
</section>
