<script lang="ts">
  import * as pdfjs from "pdfjs-dist";
  import workerUrl from "pdfjs-dist/build/pdf.worker.min.mjs?url";
  import { formatSize } from "./format";
  import { t } from "./i18n";

  pdfjs.GlobalWorkerOptions.workerSrc = workerUrl;

  let { url, size }: { url: string; size: number } = $props();

  /// Ресурсы pdf.js (cmaps, wasm, стандартные шрифты) лежат в static/pdfjs.
  const assets = "pdfjs/";

  type PageInfo = {
    index: number;
    width: number;
    height: number;
    canvas: HTMLCanvasElement | null;
    task: { cancel: () => void } | null;
  };

  let pages = $state<PageInfo[]>([]);
  let pageCount = $state(0);
  let loading = $state(true);
  let failed = $state<string | null>(null);

  let document_: pdfjs.PDFDocumentProxy | null = null;
  let loadingTask: pdfjs.PDFDocumentLoadingTask | null = null;
  let observer: IntersectionObserver | null = null;
  const visible = new Set<number>();

  const MAX_RENDER_WIDTH = 1240;

  /// Загрузка документа. Очистка — разрушение документа и observer.
  $effect(() => {
    let active = true;

    (async () => {
      try {
        const task = pdfjs.getDocument({
          url,
          cMapUrl: `${assets}cmaps/`,
          cMapPacked: true,
          standardFontDataUrl: `${assets}standard_fonts/`,
          wasmUrl: `${assets}wasm/`,
        });
        loadingTask = task;
        const doc = await task.promise;
        if (!active) {
          void task.destroy();
          return;
        }

        document_ = doc;
        pageCount = doc.numPages;

        // Размеры страниц: запросы без рендера, дешёвые.
        const info: PageInfo[] = [];
        for (let index = 1; index <= Math.min(doc.numPages, 300); index++) {
          const page = await doc.getPage(index);
          if (!active) return;
          const viewport = page.getViewport({ scale: 1 });
          info.push({
            index,
            width: viewport.width,
            height: viewport.height,
            canvas: null,
            task: null,
          });
        }
        if (!active) return;
        pages = info;
        loading = false;
      } catch (error) {
        if (active) {
          failed = error instanceof Error ? error.message : String(error);
          loading = false;
        }
      }
    })();

    return () => {
      active = false;
      const doc = document_;
      const task = loadingTask;
      document_ = null;
      loadingTask = null;
      pages = [];
      pageCount = 0;
      visible.clear();
      loading = true;
      failed = null;
      if (observer) {
        observer.disconnect();
        observer = null;
      }
      if (task) void task.destroy();
      if (doc) void doc.cleanup?.();
    };
  });

  /// Ленивый рендер: страница рисуется на canvas, когда приближается к
  /// экрану, и освобождается, когда уходит (память не растёт на весь PDF).
  $effect(() => {
    if (loading || failed || !pageCount) return;

    observer?.disconnect();
    observer = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          const index = Number((entry.target as HTMLElement).dataset.page);
          if (entry.isIntersecting) {
            visible.add(index);
            void renderPage(index);
          } else {
            visible.delete(index);
            releasePage(index);
          }
        }
      },
      { rootMargin: "600px 0px" },
    );

    // Подключаем после отрисовки DOM со страницами-заготовками.
    requestAnimationFrame(() => {
      if (observer) {
        document
          .querySelectorAll<HTMLElement>("[data-page]")
          .forEach((element) => observer?.observe(element));
      }
    });

    return () => {
      observer?.disconnect();
      observer = null;
    };
  });

  async function renderPage(index: number) {
    const info = pages[index - 1];
    const doc = document_;
    if (!info || !doc || info.canvas || info.task) return;

    const holder = document.querySelector<HTMLElement>(`[data-page="${index}"]`);
    if (!holder) return;

    const target = Math.min(
      MAX_RENDER_WIDTH,
      (holder.clientWidth || 800) * (window.devicePixelRatio || 1),
    );
    const page = await doc.getPage(info.index);
    if (!document_ || info.canvas || info.task) return;

    const viewport = page.getViewport({ scale: target / info.width });
    const canvas = document.createElement("canvas");
    canvas.width = Math.floor(viewport.width);
    canvas.height = Math.floor(viewport.height);
    canvas.style.width = "100%";
    canvas.style.display = "block";
    holder.replaceChildren(canvas);

    const context = canvas.getContext("2d");
    if (!context) return;

    try {
      const task = page.render({ canvas: canvas, canvasContext: context, viewport });
      info.task = task;
      await task.promise;
      info.task = null;
      // Если страница успела уйти из вида, canvas уже срезан с DOM:
      // не resurrect'им его, иначе страница навсегда останется пустой.
      if (canvas.isConnected) {
        info.canvas = canvas;
      } else {
        canvas.width = 0;
        canvas.height = 0;
      }
    } catch {
      // Отмена рендера при уходе страницы из вида — не ошибка.
      info.task = null;
    }
  }

  /// Ушедшая из вида страница: отменяем рендер и освобождаем canvas.
  function releasePage(index: number) {
    const info = pages[index - 1];
    info?.task?.cancel();
    if (info) {
      info.task = null;
      info.canvas = null;
    }
    document
      .querySelector<HTMLElement>(`[data-page="${index}"]`)
      ?.replaceChildren();
  }
</script>

{#if failed}
  <p class="error">{failed}</p>
{:else if loading}
  <p class="muted">{$t("pdfLoading")}</p>
{:else}
  <div class="pdf-pages">
    {#each pages as page (page.index)}
      <figure
        class="pdf-page"
        data-page={page.index}
        style:aspect-ratio={`${page.width} / ${page.height}`}
      >
        <figcaption>{$t("pageShort", { number: page.index })}</figcaption>
      </figure>
    {/each}
  </div>
  <p class="meta">
    {$t("pdfSummary", { pages: pageCount })} · {formatSize(size)}
  </p>
  {#if pageCount > pages.length}
    <p class="meta">{$t("showingFirst", { count: pages.length })}</p>
  {/if}
{/if}
