<script lang="ts">
  import { formatSize } from "./format";
  import { t } from "./i18n";
  import type { Entry, PreviewState } from "./types";

  let {
    view,
    bodyEl = $bindable(null),
    onclose,
    onopen,
    onhex,
    onextract,
    autoplayVideo,
    onpreviewenter,
    onpreviewleave,
    onpreviewinteract,
  }: {
    view: PreviewState;
    bodyEl?: HTMLElement | null;
    onclose: () => void;
    onopen: (entry: Entry, remember: boolean) => void;
    onhex: (entry: Entry, remember: boolean) => void;
    onextract: (entry: Entry) => void;
    autoplayVideo: boolean;
    onpreviewenter: () => void;
    onpreviewleave: () => void;
    onpreviewinteract: () => void;
  } = $props();

  let remember = $state(false);
  let mediaEl = $state<HTMLMediaElement | null>(null);

  const entry = $derived(view.status === "closed" ? undefined : view.entry);
  const fontUrl = $derived(
    view.status === "open" && view.payload.kind === "font" ? view.payload.url : null,
  );

  $effect(() => {
    const element = mediaEl;
    if (!element) return;

    const isVideo =
      view.status === "open" &&
      view.payload.kind === "media" &&
      view.payload.video;
    if (!isVideo) return;

    // muted обязан быть выставлен ДО play(), иначе WebKit может
    // заблокировать автоплей (и это происходило «через раз»).
    element.muted = autoplayVideo;
    if (!autoplayVideo) return;

    let cancelled = false;
    let retried = false;
    const attempt = () => {
      if (cancelled) return;
      element.play().catch(() => {
        if (cancelled || retried) return;
        retried = true;
        // WebKit иногда не успевает подготовить GStreamer-пайплайн
        // при быстрой смене источника — одна короткая повторная попытка.
        setTimeout(() => {
          if (!cancelled) void element.play().catch(() => {});
        }, 150);
      });
    };

    if (element.readyState >= 1) {
      attempt();
    } else {
      element.addEventListener("loadedmetadata", attempt, { once: true });
    }

    return () => {
      cancelled = true;
      element.removeEventListener("loadedmetadata", attempt);
    };
  });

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

<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<section
  class="preview"
  aria-label={entry?.name ?? ""}
  onmouseenter={onpreviewenter}
  onmouseleave={onpreviewleave}
  onmousedown={onpreviewinteract}
>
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
      {#if ["rpa", "zip", "7z"].includes(view.entry.ext ?? "")}
        <div class="actions extract-row">
          <button
            type="button"
            class="primary"
            onclick={(event) => action(event, () => onextract(view.entry))}
          >
            {$t("extract")}
          </button>
        </div>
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
      {#key view.payload.url}
        {#if view.payload.video}
          <!-- svelte-ignore a11y_media_has_caption -->
          <video
            class="media-video"
            bind:this={mediaEl}
            src={view.payload.url}
            controls
            preload="metadata"
            autoplay={autoplayVideo}
            muted={autoplayVideo}
            playsinline
          ></video>
        {:else}
          <audio class="media-audio" src={view.payload.url} controls preload="metadata"></audio>
        {/if}
      {/key}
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
