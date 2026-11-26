<script lang="ts">
  import { extractArchive, openExternal } from "./api";
  import { formatSize } from "./format";
  import { t } from "./i18n";
  import type { Entry, ExtractResult, PreviewState } from "./types";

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
  let extracting = $state(false);
  let extracted = $state<ExtractResult | null>(null);
  let extractError = $state<string | null>(null);

  const entry = $derived(view.status === "closed" ? undefined : view.entry);
  const fontUrl = $derived(
    view.status === "open" && view.payload.kind === "font" ? view.payload.url : null,
  );

  $effect(() => {
    entry?.path;
    extracting = false;
    extracted = null;
    extractError = null;
  });

  function openExtractedFolder() {
    if (extracted) void openExternal(extracted.dest);
  }

  async function extractCurrent() {
    if (!entry || extracting) return;
    extracting = true;
    extractError = null;
    extracted = null;
    try {
      extracted = await extractArchive(entry.path);
    } catch (error) {
      extractError = String(error);
    } finally {
      extracting = false;
    }
  }

  $effect(() => {
    const url = fontUrl;
    if (!url) return;

    const style = document.createElement("style");
    style.textContent = `@font-face{font-family:"fastview-preview";src:url("${url}");}`;
    document.head.appendChild(style);
    return () => style.remove();
  });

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
      <p class="muted">{$t("loading")}</p>
    {:else if view.status === "error"}
      <p class="error">{view.message}</p>
    {:else if view.status === "confirm"}
      <div class="confirm">
        <p><strong>{view.entry.name}</strong> — {$t("binary")}.</p>
        <p class="meta">{view.payload.mime} · {formatSize(view.payload.size)}</p>
        <div class="actions">
          <button
            type="button"
            class="primary"
            onclick={(event) => action(event, () => onopen(view.entry, remember))}
          >
            {$t("openExternal")}
          </button>
          <button
            type="button"
            onclick={(event) => action(event, () => onhex(view.entry, remember))}
          >
            Hex
          </button>
          <button type="button" onclick={(event) => action(event, onclose)}>
            {$t("cancel")}
          </button>
        </div>
        <label class="remember">
          <input type="checkbox" bind:checked={remember} />
          {$t("remember")}
        </label>
      </div>
    {:else if view.status === "open" && view.payload.kind === "text"}
      <pre>{view.payload.text}{view.payload.truncated ? "\n\n" + $t("truncated") : ""}</pre>
      <p class="meta">{view.payload.mime} · {view.payload.encoding}</p>
    {:else if view.status === "open" && view.payload.kind === "image"}
      <img src={view.payload.url} alt={view.entry.name} />
    {:else if view.status === "open" && view.payload.kind === "hex"}
      <pre class="hex"
        >{view.payload.lines}{view.payload.truncated
          ? "\n" + $t("hexTruncated", { bytes: view.payload.bytesRead, size: view.payload.size })
          : ""}</pre
      >
      <p class="meta">{view.payload.mime} · {$t("hexDump")}</p>
    {:else if view.status === "open" && view.payload.kind === "table"}
      {#if view.payload.sheet}
        <p class="meta">{$t("sheet")}: {view.payload.sheet}</p>
      {/if}
      <div class="table-wrap">
        <table>
          <thead>
            <tr>
              {#each view.payload.columns as column}
                <th>{column}</th>
              {/each}
            </tr>
          </thead>
          <tbody>
            {#each view.payload.rows as row}
              <tr>
                {#each row as cell}
                  <td>{cell}</td>
                {/each}
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
      <p class="meta">
        {view.payload.mime} · {formatSize(view.payload.size)}{view.payload.truncated
          ? " · " + $t("tableTruncated")
          : ""}
      </p>
    {:else if view.status === "open" && view.payload.kind === "archive"}
      <ul class="archive">
        {#each view.payload.entries as item}
          <li class:dir={item.isDir}>
            <span class="arc-name">{item.name}</span>
            <span class="meta">{item.isDir ? "" : formatSize(item.size)}</span>
          </li>
        {/each}
      </ul>
      <p class="meta">
        {view.payload.format} · {$t("entries", { count: view.payload.total })}{view.payload
          .truncated
          ? " · " + $t("archiveTruncated")
          : ""}
      </p>
      {#if view.entry.ext === "rpa"}
        <div class="actions extract-row">
          <button
            type="button"
            class="primary"
            disabled={extracting}
            onclick={(event) => action(event, () => void extractCurrent())}
          >
            {extracting ? $t("extracting") : $t("extract")}
          </button>
          {#if extracted}
            <button
              type="button"
              onclick={(event) => action(event, openExtractedFolder)}
            >
              {$t("openExtracted")}
            </button>
          {/if}
        </div>
        {#if extracted}
          <p class="meta extract-path" title={extracted.dest}>
            {$t("extracted", { files: extracted.files })} · {extracted.dest}
          </p>
        {/if}
        {#if extractError}
          <p class="error">{extractError}</p>
        {/if}
      {/if}
    {:else if view.status === "open" && view.payload.kind === "pdf"}
      <div class="pdf-pages">
        {#each view.payload.pages as page, index (index)}
          <figure class="pdf-page">
            <img src={page} alt={$t("pageShort", { number: index + 1 })} />
            <figcaption>{$t("pageShort", { number: index + 1 })}</figcaption>
          </figure>
        {/each}
      </div>
      <p class="meta">
        {$t("pdfSummary", { pages: view.payload.pageCount })}{view.payload.truncatedPages
          ? " · " + $t("showingFirst", { count: view.payload.pages.length })
          : ""} · {formatSize(view.payload.size)}
      </p>
    {:else if view.status === "open" && view.payload.kind === "html"}
      <iframe
        class="html-frame"
        sandbox=""
        src={view.payload.url}
        title={`HTML: ${view.entry.name}`}
      ></iframe>
      <p class="meta">{view.payload.mime} · {formatSize(view.payload.size)} · sandbox</p>
    {:else if view.status === "open" && view.payload.kind === "media"}
      {#if view.payload.video}
        <!-- svelte-ignore a11y_media_has_caption -->
        <video class="media-video" src={view.payload.url} controls preload="metadata"></video>
      {:else}
        <audio class="media-audio" src={view.payload.url} controls preload="metadata"></audio>
      {/if}
      <p class="meta">{view.payload.mime} · {formatSize(view.payload.size)}</p>
    {:else if view.status === "open" && view.payload.kind === "font"}
      <div class="font-sample">
        <p class="font-line" style="font-size: 32px">
          Съешь ещё этих мягких французских булок, да выпей чаю
        </p>
        <p class="font-line" style="font-size: 24px">ABCDEFGHIJKLMNOPQRSTUVWXYZ</p>
        <p class="font-line" style="font-size: 24px">abcdefghijklmnopqrstuvwxyz 0123456789</p>
        <p class="font-line" style="font-size: 18px">
          !@#$%^&amp;*()_+-=[]&#123;&#125;;:'",.&lt;&gt;/?\|`~
        </p>
      </div>
      <p class="meta">{view.payload.mime} · {formatSize(view.payload.size)}</p>
    {:else if view.status === "open" && view.payload.kind === "unsupported"}
      <p class="muted">{view.payload.reason}</p>
      <p class="meta">{view.payload.mime} · {formatSize(view.payload.size)}</p>
    {/if}
  </div>

  <footer>{$t("footer")}</footer>
</section>
