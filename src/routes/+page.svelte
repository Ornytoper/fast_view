<script lang="ts">
  import { onMount } from "svelte";
  import { listen } from "@tauri-apps/api/event";
  import Breadcrumbs from "$lib/Breadcrumbs.svelte";
  import FileList from "$lib/FileList.svelte";
  import PreviewPane from "$lib/PreviewPane.svelte";
  import StatusBar from "$lib/StatusBar.svelte";
  import {
    bootstrap,
    hexPreview,
    listDir,
    openExternal,
    prefetch,
    preview as fetchPreview,
  } from "$lib/api";
  import { parentDir } from "$lib/format";
  import {
    SORT_LABELS,
    filterEntries,
    sortEntries,
    type SortKey,
  } from "$lib/list";
  import type { Entry, OpenRequest, PreviewState } from "$lib/types";

  let dir = $state("");
  let entries = $state<Entry[]>([]);
  let selected = $state(0);
  let preview = $state<PreviewState>({ status: "closed" });
  let previewBody = $state<HTMLElement | null>(null);
  let listError = $state<string | null>(null);
  let query = $state("");
  let sortKey = $state<SortKey>("name");
  let sortDesc = $state(false);
  let searchInput = $state<HTMLInputElement | null>(null);
  let dirRequestId = 0;
  let previewRequestId = 0;
  let prefetchTimer: ReturnType<typeof setTimeout> | null = null;

  const BINARY_CHOICE_KEY = "fastview.binaryChoice";

  function readBinaryChoice(): "open" | "hex" | null {
    try {
      const value = sessionStorage.getItem(BINARY_CHOICE_KEY);
      return value === "open" || value === "hex" ? value : null;
    } catch {
      return null;
    }
  }

  let binaryChoice = $state<"open" | "hex" | null>(readBinaryChoice());

  const filtered = $derived(
    sortEntries(filterEntries(entries, query), sortKey, sortDesc),
  );
  const current = $derived(filtered[selected]);
  const previewOpen = $derived(preview.status !== "closed");

  function viewOf(list: Entry[]): Entry[] {
    return sortEntries(filterEntries(list, query), sortKey, sortDesc);
  }

  async function loadDir(path: string, selectPath?: string, openAfter = false) {
    const id = ++dirRequestId;
    listError = null;
    if (previewOpen) closePreview();
    try {
      const list = await listDir(path);
      if (id !== dirRequestId) return;
      entries = list;
      dir = path;
      const view = viewOf(list);
      const index = selectPath
        ? view.findIndex((entry) => entry.path === selectPath)
        : -1;
      selected = index >= 0 ? index : 0;
      const target = view[selected];
      if (openAfter && target && (!selectPath || index >= 0)) {
        void openPreviewFor(target);
      }
    } catch (e) {
      if (id === dirRequestId) listError = String(e);
    }
  }

  /** Перечитывает папку после изменений на диске, сохраняя выбор. */
  async function refresh() {
    const keepPath = current?.path ?? null;
    const openPath = preview.status === "closed" ? null : preview.entry.path;
    const id = ++dirRequestId;
    try {
      const list = await listDir(dir);
      if (id !== dirRequestId) return;
      entries = list;
      const view = viewOf(list);
      const index = keepPath
        ? view.findIndex((entry) => entry.path === keepPath)
        : -1;
      selected =
        index >= 0 ? index : Math.min(selected, Math.max(0, view.length - 1));
      if (openPath && !list.some((entry) => entry.path === openPath)) {
        closePreview();
      }
    } catch (e) {
      if (id === dirRequestId) listError = String(e);
    }
  }

  async function openPreviewFor(entry: Entry) {
    if (entry.isDir) {
      preview = {
        status: "open",
        entry,
        payload: {
          kind: "unsupported",
          mime: "inode/directory",
          binary: false,
          size: 0,
          reason: "Папка — Enter, чтобы открыть (сетка превью появится позже)",
        },
      };
      return;
    }

    const id = ++previewRequestId;
    preview = { status: "loading", entry };
    try {
      const payload = await fetchPreview(entry.path);
      if (id !== previewRequestId) return;
      if (payload.kind === "unsupported" && payload.binary) {
        if (binaryChoice === "hex") {
          await openHexFor(entry);
          return;
        }
        if (binaryChoice === "open") {
          void openExternal(entry.path);
          closePreview();
          return;
        }
        preview = { status: "confirm", entry, payload };
        return;
      }
      preview = { status: "open", entry, payload };
      schedulePrefetch();
    } catch (e) {
      if (id === previewRequestId) {
        preview = { status: "error", entry, message: String(e) };
      }
    }
  }

  async function openHexFor(entry: Entry) {
    const id = ++previewRequestId;
    preview = { status: "loading", entry };
    try {
      const payload = await hexPreview(entry.path);
      if (id !== previewRequestId) return;
      preview = { status: "open", entry, payload };
      schedulePrefetch();
    } catch (e) {
      if (id === previewRequestId) {
        preview = { status: "error", entry, message: String(e) };
      }
    }
  }

  function closePreview() {
    previewRequestId++;
    if (prefetchTimer) {
      clearTimeout(prefetchTimer);
      prefetchTimer = null;
    }
    preview = { status: "closed" };
  }

  /** Подогревает кэш для соседей через 180 мс после смены файла. */
  function schedulePrefetch() {
    if (prefetchTimer) clearTimeout(prefetchTimer);
    prefetchTimer = setTimeout(() => {
      prefetchTimer = null;
      if (!previewOpen) return;

      const neighbours: string[] = [];
      for (const offset of [-1, 1]) {
        const entry = filtered[selected + offset];
        if (entry && !entry.isDir) neighbours.push(entry.path);
      }
      if (neighbours.length) {
        void prefetch(neighbours).catch(() => {});
      }
    }, 180);
  }

  function select(index: number) {
    if (index < 0 || index >= filtered.length) return;
    selected = index;
    if (previewOpen) void openPreviewFor(filtered[index]);
  }

  function togglePreview() {
    if (!current) return;
    if (previewOpen) closePreview();
    else void openPreviewFor(current);
  }

  function navigate(path: string) {
    void loadDir(path);
  }

  function goUp() {
    if (!dir || dir === "/") return;
    void loadDir(parentDir(dir));
  }

  function activate(entry: Entry) {
    if (entry.isDir) void loadDir(entry.path);
    else void openExternal(entry.path);
  }

  function rememberChoice(choice: "open" | "hex") {
    binaryChoice = choice;
    try {
      sessionStorage.setItem(BINARY_CHOICE_KEY, choice);
    } catch {
      // sessionStorage может быть недоступен — выбор всё равно живёт в памяти.
    }
  }

  function handleOpen(entry: Entry, remember: boolean) {
    if (remember) rememberChoice("open");
    void openExternal(entry.path);
    closePreview();
  }

  function handleHex(entry: Entry, remember: boolean) {
    if (remember) rememberChoice("hex");
    void openHexFor(entry);
  }

  async function handleOpenRequest(request: OpenRequest) {
    const targetDir = request.isDir ? request.path : parentDir(request.path);
    await loadDir(
      targetDir,
      request.isDir ? undefined : request.path,
      request.openPreview,
    );
  }

  function updateQuery(value: string) {
    query = value;
    selected = 0;
    if (!previewOpen) return;
    const first = filtered[0];
    if (first) void openPreviewFor(first);
    else closePreview();
  }

  function setSort(key: SortKey) {
    if (sortKey === key) {
      sortDesc = !sortDesc;
    } else {
      sortKey = key;
      sortDesc = false;
    }
    selected = 0;
    if (previewOpen) {
      const first = filtered[0];
      if (first) void openPreviewFor(first);
    }
  }

  function focusSearch() {
    searchInput?.focus();
    searchInput?.select();
  }

  function onSearchKeydown(event: KeyboardEvent) {
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      (event.currentTarget as HTMLInputElement).blur();
      select(selected + (event.key === "ArrowDown" ? 1 : -1));
      return;
    }
    if (event.key !== "Escape") return;
    event.stopPropagation();
    updateQuery("");
    (event.currentTarget as HTMLInputElement).blur();
  }

  function scrollPreview(direction: 1 | -1) {
    const el = previewBody;
    if (!el) return;
    el.scrollBy({ top: direction * el.clientHeight * 0.9 });
  }

  function isInteractive(target: EventTarget | null): boolean {
    return (
      target instanceof HTMLElement &&
      target.closest("button, input, textarea, select, [contenteditable]") !== null
    );
  }

  function onKeydown(event: KeyboardEvent) {
    if (isInteractive(event.target)) return;

    if (event.key === "/") {
      event.preventDefault();
      focusSearch();
      return;
    }

    switch (event.code) {
      case "Space":
        event.preventDefault();
        togglePreview();
        break;
      case "Escape":
        if (previewOpen) {
          event.preventDefault();
          closePreview();
        }
        break;
      case "ArrowDown":
      case "ArrowRight":
        event.preventDefault();
        select(selected + 1);
        break;
      case "ArrowUp":
      case "ArrowLeft":
        event.preventDefault();
        select(selected - 1);
        break;
      case "Home":
        event.preventDefault();
        select(0);
        break;
      case "End":
        event.preventDefault();
        select(filtered.length - 1);
        break;
      case "PageDown":
        if (previewOpen) {
          event.preventDefault();
          scrollPreview(1);
        }
        break;
      case "PageUp":
        if (previewOpen) {
          event.preventDefault();
          scrollPreview(-1);
        }
        break;
      case "Backspace":
        event.preventDefault();
        goUp();
        break;
      case "Enter":
        if (current) {
          event.preventDefault();
          activate(current);
        }
        break;
      case "KeyH":
        if (current && !current.isDir) {
          event.preventDefault();
          void openHexFor(current);
        }
        break;
    }
  }

  onMount(() => {
    let refreshTimer: ReturnType<typeof setTimeout> | null = null;

    const unlistenOpen = listen<OpenRequest>("open-request", (event) => {
      void handleOpenRequest(event.payload);
    });

    const unlistenDir = listen("dir-changed", () => {
      if (refreshTimer) clearTimeout(refreshTimer);
      refreshTimer = setTimeout(() => {
        refreshTimer = null;
        void refresh();
      }, 200);
    });

    (async () => {
      try {
        const initial = await bootstrap();
        await loadDir(initial.dir, initial.file ?? undefined, initial.openPreview);
      } catch (e) {
        listError = String(e);
      }
    })();

    return () => {
      if (refreshTimer) clearTimeout(refreshTimer);
      if (prefetchTimer) clearTimeout(prefetchTimer);
      void unlistenOpen.then((off) => off());
      void unlistenDir.then((off) => off());
    };
  });
</script>

<svelte:window onkeydown={onKeydown} />

<div class="shell">
  <div class="app" class:with-preview={previewOpen}>
    <aside class="list-pane">
      <header class="list-header">
        <div class="nav-row">
          <Breadcrumbs {dir} onnavigate={navigate} />
          <button
            class="up"
            type="button"
            title="Наверх (Backspace)"
            onclick={(event) => {
              (event.currentTarget as HTMLElement).blur();
              goUp();
            }}>↑</button
          >
        </div>
        <div class="tools-row">
          <input
            class="search"
            type="search"
            placeholder="Поиск (/ )"
            aria-label="Поиск по имени"
            bind:this={searchInput}
            value={query}
            oninput={(event) => updateQuery((event.currentTarget as HTMLInputElement).value)}
            onkeydown={onSearchKeydown}
          />
          <div class="sort" role="group" aria-label="Сортировка">
            {#each Object.entries(SORT_LABELS) as [key, label] (key)}
              <button
                type="button"
                class:active={sortKey === key}
                onclick={(event) => {
                  (event.currentTarget as HTMLElement).blur();
                  setSort(key as SortKey);
                }}>{label}{sortKey === key ? (sortDesc ? " ↓" : " ↑") : ""}</button
              >
            {/each}
          </div>
        </div>
      </header>
      {#if listError}
        <p class="error list-error">{listError}</p>
      {/if}
      <FileList entries={filtered} {selected} onselect={select} />
    </aside>

    {#if previewOpen}
      <PreviewPane
        view={preview}
        bind:bodyEl={previewBody}
        onclose={closePreview}
        onopen={handleOpen}
        onhex={handleHex}
      />
    {/if}
  </div>

  <StatusBar entry={current} count={filtered.length} />
</div>
