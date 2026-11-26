<script lang="ts">
  import { onMount } from "svelte";
  import { listen } from "@tauri-apps/api/event";
  import { getCurrentWebview } from "@tauri-apps/api/webview";
  import Breadcrumbs from "$lib/Breadcrumbs.svelte";
  import FileList from "$lib/FileList.svelte";
  import PreviewPane from "$lib/PreviewPane.svelte";
  import StatusBar from "$lib/StatusBar.svelte";
  import {
    bootstrap,
    getSettings,
    hexPreview,
    listDir,
    openExternal,
    prefetch,
    preview as fetchPreview,
    resolvePath,
    setSettings,
  } from "$lib/api";
  import { parentDir } from "$lib/format";
  import {
    detectLocale,
    locale,
    t,
    type Locale,
  } from "$lib/i18n";
  import {
    ICON_SIZES,
    filterEntries,
    nearestIconSize,
    sortEntries,
    type SortKey,
  } from "$lib/list";
  import type { Entry, OpenRequest, PreviewState, Settings } from "$lib/types";

  let dir = $state("");
  let entries = $state<Entry[]>([]);
  let selected = $state(0);
  let preview = $state<PreviewState>({ status: "closed" });
  let previewBody = $state<HTMLElement | null>(null);
  let listError = $state<string | null>(null);
  let query = $state("");
  let sortKey = $state<SortKey>("name");
  let sortDesc = $state(false);
  let showHidden = $state(false);
  let iconSize = $state<number>(20);
  let localePref = $state("");
  let searchInput = $state<HTMLInputElement | null>(null);
  let history = $state<string[]>([]);
  let historyIndex = $state(-1);
  let dirRequestId = 0;
  let previewRequestId = 0;
  let prefetchTimer: ReturnType<typeof setTimeout> | null = null;
  let saveTimer: ReturnType<typeof setTimeout> | null = null;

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

  function visible(list: Entry[]): Entry[] {
    const base = showHidden
      ? list
      : list.filter((entry) => !entry.name.startsWith("."));
    return sortEntries(filterEntries(base, query), sortKey, sortDesc);
  }

  const filtered = $derived(visible(entries));
  const current = $derived(filtered[selected]);
  const previewOpen = $derived(preview.status !== "closed");
  const sortOptions = $derived([
    { key: "name" as SortKey, label: $t("sortName") },
    { key: "size" as SortKey, label: $t("sortSize") },
    { key: "modified" as SortKey, label: $t("sortModified") },
  ]);

  function applySettings(config: Settings) {
    sortKey = config.sortKey;
    sortDesc = config.sortDesc;
    showHidden = config.showHidden;
    iconSize = nearestIconSize(config.iconSize ?? 20);
    localePref = config.locale;
    locale.set(
      config.locale === "ru" || config.locale === "en"
        ? config.locale
        : detectLocale(),
    );
  }

  function persistSettings() {
    if (saveTimer) clearTimeout(saveTimer);
    saveTimer = setTimeout(() => {
      saveTimer = null;
      void setSettings({
        sortKey,
        sortDesc,
        showHidden,
        locale: localePref,
        iconSize,
      }).catch(() => {});
    }, 300);
  }

  type HistoryMode = "push" | "restore";

  function pushHistory(path: string) {
    if (historyIndex >= 0 && history[historyIndex] === path) return;
    history = history.slice(0, historyIndex + 1);
    history.push(path);
    historyIndex = history.length - 1;
  }

  async function loadDir(
    path: string,
    selectPath?: string,
    openAfter = false,
    historyMode: HistoryMode = "push",
  ) {
    const id = ++dirRequestId;
    listError = null;
    if (previewOpen) closePreview();
    try {
      const list = await listDir(path);
      if (id !== dirRequestId) return;
      entries = list;
      dir = path;
      if (historyMode === "push") pushHistory(path);
      const view = visible(list);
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
      const view = visible(list);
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
          reason: $t("folderReason"),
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

  function goBack() {
    if (historyIndex <= 0) return;
    historyIndex -= 1;
    void loadDir(history[historyIndex], undefined, false, "restore");
  }

  function goForward() {
    if (historyIndex >= history.length - 1) return;
    historyIndex += 1;
    void loadDir(history[historyIndex], undefined, false, "restore");
  }

  function onMouseUp(event: MouseEvent) {
    // Боковые кнопки мыши: 3 — назад, 4 — вперёд.
    if (event.button === 3) {
      event.preventDefault();
      goBack();
    } else if (event.button === 4) {
      event.preventDefault();
      goForward();
    }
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
    persistSettings();
    if (previewOpen) {
      const first = filtered[0];
      if (first) void openPreviewFor(first);
    }
  }

  function stepIconSize(direction: 1 | -1) {
    const index = ICON_SIZES.indexOf(iconSize as (typeof ICON_SIZES)[number]);
    const current = index >= 0 ? index : 0;
    const next = ICON_SIZES[
      Math.min(ICON_SIZES.length - 1, Math.max(0, current + direction))
    ];
    if (next === iconSize) return;
    iconSize = next;
    persistSettings();
  }

  function toggleHidden() {
    showHidden = !showHidden;
    selected = 0;
    persistSettings();
    if (previewOpen) {
      const first = filtered[0];
      if (first) void openPreviewFor(first);
      else closePreview();
    }
  }

  function toggleLocale() {
    const next: Locale = $locale === "ru" ? "en" : "ru";
    localePref = next;
    locale.set(next);
    persistSettings();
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

    if (
      (event.ctrlKey || event.metaKey) &&
      (event.code === "Equal" || event.code === "NumpadAdd")
    ) {
      event.preventDefault();
      stepIconSize(1);
      return;
    }

    if (
      (event.ctrlKey || event.metaKey) &&
      (event.code === "Minus" || event.code === "NumpadSubtract")
    ) {
      event.preventDefault();
      stepIconSize(-1);
      return;
    }

    if (event.altKey && event.code === "ArrowLeft") {
      event.preventDefault();
      goBack();
      return;
    }

    if (event.altKey && event.code === "ArrowRight") {
      event.preventDefault();
      goForward();
      return;
    }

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

    const unlistenClose = listen("close-request", () => {
      closePreview();
    });

    const unlistenDir = listen("dir-changed", () => {
      if (refreshTimer) clearTimeout(refreshTimer);
      refreshTimer = setTimeout(() => {
        refreshTimer = null;
        void refresh();
      }, 200);
    });

    const unlistenDrop = getCurrentWebview().onDragDropEvent((event) => {
      if (event.payload.type !== "drop") return;
      const path = event.payload.paths[0];
      if (!path) return;
      void (async () => {
        try {
          const request = await resolvePath(path);
          await handleOpenRequest(request);
        } catch (e) {
          listError = String(e);
        }
      })();
    });

    (async () => {
      try {
        const [initial, config] = await Promise.all([
          bootstrap(),
          getSettings().catch(() => null),
        ]);
        if (config) applySettings(config);
        await loadDir(initial.dir, initial.file ?? undefined, initial.openPreview);
      } catch (e) {
        listError = String(e);
      }
    })();

    return () => {
      if (refreshTimer) clearTimeout(refreshTimer);
      if (prefetchTimer) clearTimeout(prefetchTimer);
      if (saveTimer) clearTimeout(saveTimer);
      void unlistenOpen.then((off) => off());
      void unlistenClose.then((off) => off());
      void unlistenDir.then((off) => off());
      void unlistenDrop.then((off) => off());
    };
  });
</script>

<svelte:window onkeydown={onKeydown} onmouseup={onMouseUp} />

<div class="shell">
  <div class="app" class:with-preview={previewOpen}>
    <aside class="list-pane">
      <header class="list-header">
        <div class="nav-row">
          <div class="nav-buttons">
            <button
              class="nav-btn"
              type="button"
              disabled={historyIndex <= 0}
              title={$t("back")}
              onclick={(event) => {
                (event.currentTarget as HTMLElement).blur();
                goBack();
              }}>←</button
            >
            <button
              class="nav-btn"
              type="button"
              disabled={historyIndex >= history.length - 1}
              title={$t("forward")}
              onclick={(event) => {
                (event.currentTarget as HTMLElement).blur();
                goForward();
              }}>→</button
            >
          </div>
          <Breadcrumbs {dir} onnavigate={navigate} />
          <button
            class="up"
            type="button"
            title={$t("up")}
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
            placeholder={$t("search")}
            aria-label={$t("search")}
            bind:this={searchInput}
            value={query}
            oninput={(event) => updateQuery((event.currentTarget as HTMLInputElement).value)}
            onkeydown={onSearchKeydown}
          />
          <button
            type="button"
            class="toggle"
            class:active={showHidden}
            title={$t("hidden")}
            onclick={(event) => {
              (event.currentTarget as HTMLElement).blur();
              toggleHidden();
            }}>{$t("hidden")}</button
          >
          <div
            class="icon-size"
            role="group"
            aria-label={$t("iconSize")}
            title={$t("iconSize")}
          >
            <button
              type="button"
              class="toggle"
              disabled={iconSize <= ICON_SIZES[0]}
              title={$t("iconSmaller")}
              aria-label={$t("iconSmaller")}
              onclick={(event) => {
                (event.currentTarget as HTMLElement).blur();
                stepIconSize(-1);
              }}>−</button
            >
            <span class="icon-size-value">{iconSize}px</span>
            <button
              type="button"
              class="toggle"
              disabled={iconSize >= ICON_SIZES[ICON_SIZES.length - 1]}
              title={$t("iconLarger")}
              aria-label={$t("iconLarger")}
              onclick={(event) => {
                (event.currentTarget as HTMLElement).blur();
                stepIconSize(1);
              }}>+</button
            >
          </div>
          <div class="sort" role="group" aria-label={$t("sortName")}>
            {#each sortOptions as option (option.key)}
              <button
                type="button"
                class:active={sortKey === option.key}
                onclick={(event) => {
                  (event.currentTarget as HTMLElement).blur();
                  setSort(option.key);
                }}>{option.label}{sortKey === option.key ? (sortDesc ? " ↓" : " ↑") : ""}</button
              >
            {/each}
          </div>
          <button
            type="button"
            class="toggle lang"
            title={$t("language")}
            onclick={(event) => {
              (event.currentTarget as HTMLElement).blur();
              toggleLocale();
            }}>{$locale === "ru" ? "EN" : "RU"}</button
          >
        </div>
      </header>
      {#if listError}
        <p class="error list-error">{listError}</p>
      {/if}
      <FileList
        entries={filtered}
        {selected}
        {iconSize}
        onselect={select}
        onactivate={activate}
      />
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
