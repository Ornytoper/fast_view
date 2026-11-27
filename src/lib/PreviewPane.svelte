<script lang="ts">
  import { debugLog } from "./api";
  import { formatSize } from "./format";
  import { t } from "./i18n";
  import type { Entry, PreviewState } from "./types";

  let {
    view,
    visible,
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
    visible: boolean;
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
  let mediaEl = $state<HTMLVideoElement | null>(null);
  let mediaSrc = $state<string | null>(null);

  const mediaPayload = $derived(
    view.status === "open" && view.payload.kind === "media" ? view.payload : null,
  );
  const videoActive = $derived(mediaPayload?.video === true);

  $effect(() => {
    const payload = mediaPayload;
    if (payload?.video) mediaSrc = payload.url;
  });

  const entry = $derived(view.status === "closed" ? undefined : view.entry);
  const fontUrl = $derived(
    view.status === "open" && view.payload.kind === "font" ? view.payload.url : null,
  );

  $effect(() => {
    const element = mediaEl;
    const url = mediaSrc;
    const active = videoActive;
    if (!element || !url) return;

    const showingOther =
      view.status === "open" &&
      !(view.payload.kind === "media" && view.payload.video);

    // Во время загрузки следующего видео элемент не трогаем: пауза
    // останавливает загрузку и может «заморозить» canplay.
    if (!active) {
      if (view.status === "closed" || showingOther) {
        element.pause();
        void debugLog(`media paused (not active)`);
      }
      return;
    }

    // muted обязан быть выставлен ДО play(), иначе WebKit блокирует автоплей.
    element.muted = autoplayVideo;
    if (!autoplayVideo) return;

    let cancelled = false;
    let retries = 0;
    let watchdog: ReturnType<typeof setTimeout> | null = null;

    const tryPlay = () => {
      if (cancelled) return;
      element.muted = true;
      void debugLog(`play attempt ready=${element.readyState} url=${url}`);
      element.play().catch((error) => {
        void debugLog(`play rejected: ${error?.name ?? "?"} ${error?.message ?? ""}`);
        scheduleRetry();
      });
    };

    const scheduleRetry = () => {
      if (cancelled || retries >= 2) return;
      retries += 1;
      void debugLog(`retry #${retries} url=${url}`);
      // cache-busting: заставляет WebKit создать новый пайплайн вместо
      // залипшего (load() того же URL не всегда помогает).
      element.muted = true;
      element.src = `${url}${url.includes("?") ? "&" : "?"}r=${retries}`;
      element.load();
      element.play().catch(() => {});
    };

    const armWatchdog = () => {
      if (watchdog) clearTimeout(watchdog);
      watchdog = setTimeout(() => {
        watchdog = null;
        if (cancelled) return;
        if (element.currentTime < 0.05 && element.readyState < 3) {
          scheduleRetry();
        }
      }, 2500);
    };

    element.addEventListener("pause", () => void debugLog(`video paused by user/engine`));
    element.addEventListener("canplay", tryPlay);
    element.addEventListener("loadeddata", tryPlay);
    element.addEventListener("error", scheduleRetry);
    // Даже если play() вернёт AbortError (прерывание load) — загрузка
    // продолжится, а canplay/loadeddata снова вызовут play().
    tryPlay();
    armWatchdog();
    const sample = () => {
      void debugLog(`video time=${element.currentTime.toFixed(2)} paused=${element.paused} ready=${element.readyState} ended=${element.ended}`);
    };
    const sampleTimer = setTimeout(sample, 1500);
    const sampleTimer2 = setTimeout(sample, 3000);

    return () => {
      cancelled = true;
      if (watchdog) clearTimeout(watchdog);
      clearTimeout(sampleTimer);
      clearTimeout(sampleTimer2);
      element.removeEventListener("canplay", tryPlay);
      element.removeEventListener("loadeddata", tryPlay);
      element.removeEventListener("error", scheduleRetry);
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
  class:hidden={!visible}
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
    <div class="media-holder" class:hidden={!videoActive}>
      <!-- svelte-ignore a11y_media_has_caption -->
      <video
        class="media-video"
        bind:this={mediaEl}
        src={mediaSrc ?? undefined}
        controls
        preload="metadata"
        autoplay={autoplayVideo}
        muted={autoplayVideo}
        playsinline
      ></video>
    </div>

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
      {#if !view.payload.video}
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
