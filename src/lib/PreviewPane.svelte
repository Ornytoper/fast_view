<script lang="ts">
  import { formatSize } from "./format";
  import type { Entry, PreviewState } from "./types";

  let {
    view,
    bodyEl = $bindable(null),
    onclose,
    onopen,
    onhex,
  }: {
    view: PreviewState;
    bodyEl?: HTMLElement | null;
    onclose: () => void;
    onopen: (entry: Entry, remember: boolean) => void;
    onhex: (entry: Entry, remember: boolean) => void;
  } = $props();

  let remember = $state(false);

  const entry = $derived(view.status === "closed" ? undefined : view.entry);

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
    {#if view.status === "loading"}
      <p class="muted">Загрузка…</p>
    {:else if view.status === "error"}
      <p class="error">{view.message}</p>
    {:else if view.status === "confirm"}
      <div class="confirm">
        <p><strong>{view.entry.name}</strong> — бинарный файл.</p>
        <p class="meta">{view.payload.mime} · {formatSize(view.payload.size)}</p>
        <div class="actions">
          <button
            type="button"
            class="primary"
            onclick={(event) => action(event, () => onopen(view.entry, remember))}
          >
            Открыть в системе
          </button>
          <button
            type="button"
            onclick={(event) => action(event, () => onhex(view.entry, remember))}
          >
            Hex
          </button>
          <button type="button" onclick={(event) => action(event, onclose)}>Отмена</button>
        </div>
        <label class="remember">
          <input type="checkbox" bind:checked={remember} />
          Запомнить выбор до конца сессии
        </label>
      </div>
    {:else if view.status === "open" && view.payload.kind === "text"}
      <pre>{view.payload.text}{view.payload.truncated ? "\n\n… файл обрезан" : ""}</pre>
      <p class="meta">{view.payload.mime} · {view.payload.encoding}</p>
    {:else if view.status === "open" && view.payload.kind === "image"}
      <img src={view.payload.url} alt={view.entry.name} />
    {:else if view.status === "open" && view.payload.kind === "hex"}
      <pre class="hex"
        >{view.payload.lines}{view.payload.truncated
          ? `\n… показаны первые ${view.payload.bytesRead} байт из ${view.payload.size}`
          : ""}</pre
      >
      <p class="meta">{view.payload.mime} · hex-дамп</p>
    {:else if view.status === "open" && view.payload.kind === "unsupported"}
      <p class="muted">{view.payload.reason}</p>
      <p class="meta">{view.payload.mime} · {formatSize(view.payload.size)}</p>
    {/if}
  </div>

  <footer>Space — закрыть · H — hex · ↑↓ — выбор · PgUp/PgDn — прокрутка · Enter — открыть</footer>
</section>
