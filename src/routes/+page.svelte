<script lang="ts">
  import { onMount } from "svelte";
  import { listen } from "@tauri-apps/api/event";
  import { open as openDialog } from "@tauri-apps/plugin-dialog";
  import { getCurrentWebview } from "@tauri-apps/api/webview";
  import Breadcrumbs from "$lib/Breadcrumbs.svelte";
  import FileList from "$lib/FileList.svelte";
  import PreviewPane from "$lib/PreviewPane.svelte";
  import StatusBar from "$lib/StatusBar.svelte";
  import {
    bootstrap,
    createDir,
    debugLog,
    createDirectory,
    extractArchive,
    getSettings,
    hexPreview,
    listDir,
    openExternal,
    pastePaths,
    prefetch,
    preview as fetchPreview,
    renamePath,
    resolvePath,
    setSettings,
    trashPaths,
    videoPoster,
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
    isImage,
    isVideo,
    nearestIconSize,
    sortEntries,
    type SortKey,
  } from "$lib/list";
  import type {
    Entry,
    ExtractProgress,
    ExtractResult,
    SelectModifiers,
    OpenRequest,
    PreviewState,
    Settings,
  } from "$lib/types";

  let dir = $state("");
  let entries = $state<Entry[]>([]);
  let selected = $state(0);
  let marked = $state<Set<string>>(new Set());
  let anchor = $state(0);
  let preview = $state<PreviewState>({ status: "closed" });
  let poster = $state<string | null>(null);
  let posterPath: string | null = null;
  let posterRequest = 0;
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
  let lastExtractDir = $state("");
  let hoverAutoplay = $state(true);
  let clipboard = $state<{ paths: string[]; cut: boolean } | null>(null);

  /// Предзагрузка картинки: к моменту Space/стрелки WebKit уже держит её
  /// в кэше, поэтому панель не ждёт декодирования.
  const preloadedImages = new Set<string>();
  const preloadQueue: HTMLImageElement[] = [];
  let preloadTimer: ReturnType<typeof setTimeout> | null = null;

  function preloadImage(path: string) {
    if (preloadedImages.has(path)) return;
    preloadedImages.add(path);
    const image = new Image();
    image.src = `fastview://localhost/?p=${encodeURIComponent(path)}`;
    preloadQueue.push(image);
    while (preloadQueue.length > 6) preloadQueue.shift();
    if (preloadedImages.size > 2000) preloadedImages.clear();
  }
  let menu = $state<{ index: number; x: number; y: number } | null>(null);
  let notice = $state<string | null>(null);
  let noticeTimer: ReturnType<typeof setTimeout> | null = null;
  let hoverOwned = $state(false);
  let hoverPinned = $state(false);
  let hoverTimer: ReturnType<typeof setTimeout> | null = null;
  let hoverCloseTimer: ReturnType<typeof setTimeout> | null = null;

  type Dialog =
    | { kind: "extract"; entry: Entry; result: ExtractResult | null }
    | { kind: "extractFolder"; entry: Entry; parent: string }
    | { kind: "rename"; entry: Entry }
    | { kind: "newFolder" }
    | { kind: "delete"; entries: Entry[] };

  let dialog = $state<Dialog | null>(null);
  let dialogValue = $state("");
  let dialogError = $state<string | null>(null);
  let dialogBusy = $state(false);
  let extractProgress = $state<ExtractProgress | null>(null);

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
  const selectionCount = $derived(
    filtered.reduce((count, entry) => count + (marked.has(entry.path) ? 1 : 0), 0),
  );
  const selectedEntries = $derived.by(() => {
    const picked = filtered.filter((entry) => marked.has(entry.path));
    if (picked.length) return picked;
    return current ? [current] : [];
  });
  const previewOpen = $derived(preview.status !== "closed");
  const menuEntry = $derived(menu ? filtered[menu.index] : undefined);
  const extractPercent = $derived.by(() => {
    const progress = extractProgress;
    if (!progress || progress.total_bytes <= 0) return null;
    return Math.min(100, Math.round((progress.done_bytes / progress.total_bytes) * 100));
  });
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
    lastExtractDir = config.lastExtractDir ?? "";
    hoverAutoplay = config.hoverAutoplay ?? true;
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
        lastExtractDir,
        hoverAutoplay,
      }).catch(() => {});
    }, 200);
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
    const fromDir = dir;
    listError = null;
    dropHoverPreview();
    if (previewOpen) closePreview();
    try {
      const list = await listDir(path);
      if (id !== dirRequestId) return;
      entries = list;
      dir = path;
      if (historyMode === "push") pushHistory(path);
      const view = visible(list);
      // Возврат в родительскую папку (Backspace, ↑, хлебные крошки, история):
      // курсор встаёт на папку, из которой только что вышли.
      const anchorPath =
        selectPath ??
        (fromDir && parentDir(fromDir) === path ? fromDir : undefined);
      const index = anchorPath
        ? view.findIndex((entry) => entry.path === anchorPath)
        : -1;
      resetSelection(index >= 0 ? index : 0);
      const target = view[selected];
      if (openAfter && target && (!selectPath || index >= 0)) {
        void openPreviewFor(target);
      }
    } catch (e) {
      if (id === dirRequestId) listError = String(e);
    }
  }

  /** Совпадают ли два листинга: без изменений не трогаем список. */
  function sameListing(a: Entry[], b: Entry[]): boolean {
    if (a.length !== b.length) return false;
    for (let i = 0; i < a.length; i++) {
      const left = a[i];
      const right = b[i];
      if (
        left.path !== right.path ||
        left.size !== right.size ||
        left.modifiedMs !== right.modifiedMs ||
        left.isDir !== right.isDir ||
        left.hasSubdirs !== right.hasSubdirs
      ) {
        return false;
      }
    }
    return true;
  }

  /** Перечитывает папку после изменений на диске, сохраняя выбор. */
  async function refresh() {
    const fallbackPath = current?.path ?? null;
    const openPath = preview.status === "closed" ? null : preview.entry.path;
    const id = ++dirRequestId;
    try {
      const list = await listDir(dir);
      if (id !== dirRequestId) return;
      if (sameListing(entries, list)) return;

      // Курсор мог уехать стрелками, пока читали папку: сохраняем
      // актуальную строку, а не ту, что была в начале обновления.
      const keepPath = current?.path ?? fallbackPath;
      entries = list;
      const view = visible(list);
      const index = keepPath
        ? view.findIndex((entry) => entry.path === keepPath)
        : -1;
      keepSelection(
        index >= 0 ? index : Math.min(selected, Math.max(0, view.length - 1)),
      );
      if (openPath && !list.some((entry) => entry.path === openPath)) {
        closePreview();
      }
    } catch (e) {
      if (id === dirRequestId) listError = String(e);
    }
  }

  /** Кадр-подложка: приходит раньше, чем готово видео. */
  async function loadPoster(entry: Entry) {
    const id = ++posterRequest;
    const url = await videoPoster(entry.path).catch(() => null);
    if (id !== posterRequest || !url) return;
    if (preview.status === "closed" || preview.entry.path !== entry.path) return;
    poster = url;
    posterPath = entry.path;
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
    // Тот же файл (повторное наведение) — подложку не перезапрашиваем,
    // иначе на мгновение мелькает пустой кадр.
    const keepPoster = posterPath === entry.path && poster !== null;
    if (!keepPoster) {
      poster = null;
      posterPath = null;
    }
    if (isVideo(entry) && !keepPoster) {
      void loadPoster(entry);
    } else if (!keepPoster) {
      posterRequest++;
    }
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
    poster = null;
    posterPath = null;
    posterRequest++;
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
    hoverOwned = false;
    hoverPinned = false;
    previewRequestId++;
    posterRequest++;
    poster = null;
    posterPath = null;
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
        if (!entry || entry.isDir) continue;
        neighbours.push(entry.path);
        if (isImage(entry)) preloadImage(entry.path);
      }
      if (neighbours.length) {
        void prefetch(neighbours).catch(() => {});
      }
    }, 180);
  }

  /** Курсор на одной строке, групповой выбор сброшен. */
  function resetSelection(index: number) {
    const clamped = Math.max(0, Math.min(index, filtered.length - 1));
    selected = clamped;
    anchor = clamped;
    const entry = filtered[clamped];
    marked = entry ? new Set([entry.path]) : new Set();
  }

  /** Сохраняет групповой выбор после перечитывания папки. */
  function keepSelection(index: number) {
    const clamped = Math.max(0, Math.min(index, filtered.length - 1));
    selected = clamped;
    const valid = new Set(
      filtered
        .filter((entry) => marked.has(entry.path))
        .map((entry) => entry.path),
    );
    if (!valid.size) {
      const entry = filtered[clamped];
      if (entry) valid.add(entry.path);
      anchor = clamped;
    }
    marked = valid;
  }

  function selectAll() {
    marked = new Set(filtered.map((entry) => entry.path));
  }

  /** Клик по строке: Shift — диапазон, Ctrl — добавить/убрать строку. */
  function selectRow(index: number, modifiers: SelectModifiers) {
    if (index < 0 || index >= filtered.length) return;
    dropHoverPreview();
    const entry = filtered[index];

    if (modifiers.shift) {
      const from = Math.min(anchor, index);
      const to = Math.max(anchor, index);
      const range = filtered.slice(from, to + 1).map((item) => item.path);
      marked = modifiers.ctrl ? new Set([...marked, ...range]) : new Set(range);
      selected = index;
    } else if (modifiers.ctrl) {
      const next = new Set(marked);
      if (next.has(entry.path)) next.delete(entry.path);
      else next.add(entry.path);
      // Полностью пустой выбор оставлять нельзя — строка под курсором
      // должна оставаться активной.
      if (!next.size) next.add(entry.path);
      selected = index;
      anchor = index;
      marked = next;
    } else {
      resetSelection(index);
    }

    if (previewOpen) void openPreviewFor(entry);
  }

  /** Shift+стрелки: диапазон от якоря до нового курсора. */
  function extendSelection(index: number) {
    if (index < 0 || index >= filtered.length) return;
    dropHoverPreview();
    const from = Math.min(anchor, index);
    const to = Math.max(anchor, index);
    marked = new Set(filtered.slice(from, to + 1).map((entry) => entry.path));
    selected = index;
    if (previewOpen) void openPreviewFor(filtered[index]);
  }

  function select(index: number, autoPreview = false) {
    if (index < 0 || index >= filtered.length) return;
    dropHoverPreview();
    resetSelection(index);
    const entry = filtered[index];
    if (previewOpen) {
      void openPreviewFor(entry);
    } else if (autoPreview && hoverAutoplay && isVideo(entry)) {
      // Стрелки при включённом автоплее открывают и запускают видео.
      void openPreviewFor(entry);
    }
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
    else if (["rpa", "zip", "7z"].includes(entry.ext ?? "")) openExtractDialog(entry);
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

    // Папка уже открыта: не перечитываем её. В каталоге с 12k файлов
    // полный list_dir стоит ~0.7 с, а Space из Nautilus жмут часто.
    if (targetDir === dir) {
      if (request.isDir) return;
      const index = filtered.findIndex((entry) => entry.path === request.path);
      if (index >= 0) {
        resetSelection(index);
        if (request.openPreview) void openPreviewFor(filtered[index]);
        return;
      }
    }

    await loadDir(
      targetDir,
      request.isDir ? undefined : request.path,
      request.openPreview,
    );
  }

  function updateQuery(value: string) {
    query = value;
    resetSelection(0);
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
    resetSelection(0);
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
    resetSelection(0);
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

  function dropHoverPreview() {
    if (hoverTimer) {
      clearTimeout(hoverTimer);
      hoverTimer = null;
    }
    if (hoverCloseTimer) {
      clearTimeout(hoverCloseTimer);
      hoverCloseTimer = null;
    }
    hoverOwned = false;
    hoverPinned = false;
  }

  function onRowHover(entry: Entry, _event: MouseEvent) {
    if (isImage(entry)) {
      if (preloadTimer) clearTimeout(preloadTimer);
      preloadTimer = setTimeout(() => {
        preloadTimer = null;
        preloadImage(entry.path);
      }, 120);
    }

    if (!hoverAutoplay || !isVideo(entry)) return;
    if (hoverCloseTimer) {
      clearTimeout(hoverCloseTimer);
      hoverCloseTimer = null;
    }
    if (hoverTimer) clearTimeout(hoverTimer);

    hoverTimer = setTimeout(() => {
      hoverTimer = null;
      if (!hoverAutoplay) return;

      // Наведение всегда показывает видео под курсором — даже если панель
      // была открыта вручную. Так переключение мышью продолжает работать
      // после стрелок и кликов.
      if (!previewOpen) hoverPinned = false;
      hoverOwned = true;
      void openPreviewFor(entry);
    }, 200);
  }

  function onRowHoverEnd(_entry: Entry) {
    if (preloadTimer) {
      clearTimeout(preloadTimer);
      preloadTimer = null;
    }
    if (hoverTimer) {
      clearTimeout(hoverTimer);
      hoverTimer = null;
    }
    if (!hoverOwned || hoverPinned) return;
    if (hoverCloseTimer) clearTimeout(hoverCloseTimer);

    hoverCloseTimer = setTimeout(() => {
      hoverCloseTimer = null;
      if (!hoverOwned || hoverPinned) return;
      hoverOwned = false;
      closePreview();
    }, 250);
  }

  function keepHoverPreview() {
    if (hoverCloseTimer) {
      clearTimeout(hoverCloseTimer);
      hoverCloseTimer = null;
    }
  }

  function leaveHoverPane() {
    if (!hoverOwned || hoverPinned) return;
    dropHoverPreview();
    closePreview();
  }

  function pinHoverPreview() {
    // Клик внутри панели закрепляет её: уход курсора не закроет,
    // но наведение на другое видео по-прежнему переключает превью.
    if (hoverOwned) hoverPinned = true;
  }

  function showNotice(message: string) {
    notice = message;
    if (noticeTimer) clearTimeout(noticeTimer);
    noticeTimer = setTimeout(() => {
      notice = null;
      noticeTimer = null;
    }, 4000);
  }

  function openMenu(index: number, event: MouseEvent) {
    event.preventDefault();
    (event.currentTarget as HTMLElement | null)?.blur();
    dropHoverPreview();
    const entry = filtered[index];
    if (entry && !marked.has(entry.path)) {
      anchor = index;
      marked = new Set([entry.path]);
    }
    selected = index;
    menu = {
      index,
      x: Math.min(event.clientX, window.innerWidth - 250),
      y: Math.min(event.clientY, window.innerHeight - 330),
    };
  }

  function openExtractDialog(entry: Entry) {
    menu = null;
    dialogError = null;
    dialogBusy = false;
    extractProgress = null;
    const stem = entry.name.replace(/\.[^.]+$/, "");
    dialogValue = lastExtractDir || `${parentDir(entry.path)}/${stem}`;
    dialog = { kind: "extract", entry, result: null };
  }

  function openExtractFolderDialog() {
    if (dialog?.kind !== "extract") return;
    const parent = dialogValue.trim() || parentDir(dialog.entry.path);
    dialogValue = "";
    dialogError = null;
    dialog = { kind: "extractFolder", entry: dialog.entry, parent };
  }

  async function runExtractFolder() {
    if (dialog?.kind !== "extractFolder") return;
    const name = dialogValue.trim();
    if (!name) {
      dialogError = $t("newFolder");
      return;
    }
    dialogBusy = true;
    dialogError = null;
    try {
      const created = await createDirectory(`${dialog.parent}/${name}`);
      dialog = { kind: "extract", entry: dialog.entry, result: null };
      dialogValue = created;
    } catch (error) {
      dialogError = String(error);
    } finally {
      dialogBusy = false;
    }
  }

  async function browseForDir() {
    try {
      const selectedPath = await openDialog({
        directory: true,
        defaultPath: dialogValue,
      });
      if (typeof selectedPath === "string") dialogValue = selectedPath;
    } catch (error) {
      dialogError = String(error);
    }
  }

  async function runExtract() {
    if (dialog?.kind !== "extract" || dialogBusy) return;
    dialogBusy = true;
    dialogError = null;
    extractProgress = null;
    const entry = dialog.entry;
    const target = dialogValue.trim();
    try {
      const result = await extractArchive(entry.path, target || undefined);
      lastExtractDir = result.dest;
      persistSettings();
      dialog = { kind: "extract", entry, result };
      void refresh();
    } catch (error) {
      dialogError = String(error);
    } finally {
      dialogBusy = false;
      extractProgress = null;
    }
  }

  function openExtractedResult() {
    if (dialog?.kind === "extract" && dialog.result) {
      void openExternal(dialog.result.dest);
    }
  }

  function openRenameDialog(entry: Entry) {
    menu = null;
    dialogValue = entry.name;
    dialogError = null;
    dialog = { kind: "rename", entry };
  }

  async function runRename() {
    if (dialog?.kind !== "rename") return;
    dialogBusy = true;
    dialogError = null;
    try {
      await renamePath(dialog.entry.path, dialogValue);
      dialog = null;
      showNotice($t("renamed"));
      await refresh();
    } catch (error) {
      dialogError = String(error);
    } finally {
      dialogBusy = false;
    }
  }

  function openNewFolderDialog() {
    menu = null;
    dialogValue = "";
    dialogError = null;
    dialog = { kind: "newFolder" };
  }

  async function runNewFolder() {
    if (dialog?.kind !== "newFolder") return;
    dialogBusy = true;
    dialogError = null;
    try {
      await createDir(dir, dialogValue);
      dialog = null;
      showNotice($t("folderCreated"));
      await refresh();
    } catch (error) {
      dialogError = String(error);
    } finally {
      dialogBusy = false;
    }
  }

  function openDeleteDialog(entries: Entry[]) {
    if (!entries.length) return;
    menu = null;
    dialogError = null;
    dialog = { kind: "delete", entries };
  }

  async function runDelete() {
    if (dialog?.kind !== "delete") return;
    dialogBusy = true;
    dialogError = null;
    try {
      await trashPaths(dialog.entries.map((entry) => entry.path));
      dialog = null;
      showNotice($t("deleted"));
      await refresh();
    } catch (error) {
      dialogError = String(error);
      // Часть файлов могла уже уйти в корзину — список должен быть честным.
      await refresh();
    } finally {
      dialogBusy = false;
    }
  }

  function copySelection(cut: boolean) {
    const entries = selectedEntries;
    if (!entries.length) return;
    clipboard = { paths: entries.map((entry) => entry.path), cut };
    showNotice(
      entries.length === 1
        ? $t(cut ? "cutDone" : "copied", { name: entries[0].name })
        : $t(cut ? "cutMany" : "copiedMany", { count: entries.length }),
    );
  }

  async function pasteClipboard() {
    if (!clipboard || !dir) return;
    try {
      const created = await pastePaths(clipboard.paths, dir, clipboard.cut);
      if (clipboard.cut) clipboard = null;
      showNotice($t("pasted", { count: created.length }));
      await refresh();
    } catch (error) {
      showNotice(String(error));
    }
  }

  function dialogKeydown(event: KeyboardEvent) {
    if (event.key !== "Enter") return;
    event.preventDefault();
    void dialogSubmit();
  }

  async function dialogSubmit() {
    if (!dialog) return;
    switch (dialog.kind) {
      case "extract":
        await runExtract();
        break;
      case "extractFolder":
        await runExtractFolder();
        break;
      case "rename":
        await runRename();
        break;
      case "newFolder":
        await runNewFolder();
        break;
      case "delete":
        await runDelete();
        break;
    }
  }

  function toggleHoverAutoplay() {
    const closeHover = hoverAutoplay && hoverOwned;
    hoverAutoplay = !hoverAutoplay;
    dropHoverPreview();
    if (closeHover) closePreview();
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
    void debugLog(`key code=${event.code} target=${(event.target as HTMLElement)?.tagName} previewOpen=${previewOpen} hoverOwned=${hoverOwned}`);
    if (isInteractive(event.target)) return;
    if (hoverOwned) keepHoverPreview();

    if (dialog || menu) {
      if (event.code === "Escape") {
        event.preventDefault();
        dialog = null;
        menu = null;
      }
      return;
    }

    if (event.code === "F2" && current) {
      event.preventDefault();
      openRenameDialog(current);
      return;
    }

    if (event.code === "Delete" && selectedEntries.length) {
      event.preventDefault();
      openDeleteDialog(selectedEntries);
      return;
    }

    if ((event.ctrlKey || event.metaKey) && event.code === "KeyA") {
      event.preventDefault();
      selectAll();
      return;
    }

    if (event.code === "F5") {
      event.preventDefault();
      void refresh();
      return;
    }

    if ((event.ctrlKey || event.metaKey) && event.shiftKey && event.code === "KeyN") {
      event.preventDefault();
      openNewFolderDialog();
      return;
    }

    if ((event.ctrlKey || event.metaKey) && event.code === "KeyC" && current) {
      event.preventDefault();
      copySelection(false);
      return;
    }

    if ((event.ctrlKey || event.metaKey) && event.code === "KeyX" && current) {
      event.preventDefault();
      copySelection(true);
      return;
    }

    if ((event.ctrlKey || event.metaKey) && event.code === "KeyV") {
      event.preventDefault();
      void pasteClipboard();
      return;
    }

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
        if (selectionCount > 1) {
          event.preventDefault();
          resetSelection(selected);
        } else if (previewOpen) {
          event.preventDefault();
          closePreview();
        }
        break;
      case "ArrowDown":
      case "ArrowRight":
        event.preventDefault();
        if (event.shiftKey) extendSelection(selected + 1);
        else select(selected + 1, true);
        break;
      case "ArrowUp":
      case "ArrowLeft":
        event.preventDefault();
        if (event.shiftKey) extendSelection(selected - 1);
        else select(selected - 1, true);
        break;
      case "Home":
        event.preventDefault();
        if (event.shiftKey) extendSelection(0);
        else select(0, true);
        break;
      case "End":
        event.preventDefault();
        if (event.shiftKey) extendSelection(filtered.length - 1);
        else select(filtered.length - 1, true);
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

    const unlistenExtract = listen<ExtractProgress>("extract-progress", (event) => {
      extractProgress = event.payload;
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
      if (noticeTimer) clearTimeout(noticeTimer);
      if (hoverTimer) clearTimeout(hoverTimer);
      if (hoverCloseTimer) clearTimeout(hoverCloseTimer);
      if (preloadTimer) clearTimeout(preloadTimer);
      void unlistenOpen.then((off) => off());
      void unlistenClose.then((off) => off());
      void unlistenExtract.then((off) => off());
      void unlistenDir.then((off) => off());
      void unlistenDrop.then((off) => off());
    };
  });
</script>

<svelte:window onkeydown={onKeydown} onmouseup={onMouseUp} />

<div class="shell">
  <div class="app" class:with-preview={previewOpen}>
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
        <button
          type="button"
          class="toggle"
          class:active={hoverAutoplay}
          title={$t("autoplayHint")}
          onclick={(event) => {
            (event.currentTarget as HTMLElement).blur();
            toggleHoverAutoplay();
          }}>{$t("autoplay")}</button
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
    </header>    <aside class="list-pane">
      {#if listError}
        <p class="error list-error">{listError}</p>
      {/if}
      <FileList
        entries={filtered}
        {selected}
        {marked}
        {iconSize}
        onselect={selectRow}
        onactivate={activate}
        onmenu={openMenu}
        onhover={onRowHover}
        onhoverend={onRowHoverEnd}
        onlistscroll={dropHoverPreview}
      />
    </aside>

    <PreviewPane
      view={preview}
      visible={previewOpen}
      bind:bodyEl={previewBody}
      onclose={closePreview}
      onopen={handleOpen}
      onhex={handleHex}
      onextract={openExtractDialog}
      autoplayVideo={hoverAutoplay}
      poster={poster}
      onpreviewenter={keepHoverPreview}
      onpreviewleave={leaveHoverPane}
      onpreviewinteract={pinHoverPreview}
    />
  </div>

  <StatusBar entry={current} count={filtered.length} selected={selectionCount} />

  {#if notice}
    <div class="notice">{notice}</div>
  {/if}

</div>

{#if menu && menuEntry}
  <button
    type="button"
    class="menu-backdrop"
    aria-label={$t("close")}
    onclick={() => (menu = null)}
    oncontextmenu={(event) => {
      event.preventDefault();
      menu = null;
    }}
  ></button>
  <div class="context-menu" role="menu" style={`left: ${menu.x}px; top: ${menu.y}px`}>
    {#if menuEntry.isDir && selectionCount <= 1}
      <button
        type="button"
        role="menuitem"
        onclick={() => {
          const entry = menuEntry;
          menu = null;
          if (entry) activate(entry);
        }}>{$t("open")}</button
      >
    {/if}
    {#if menuEntry.ext === "rpa" && selectionCount <= 1}
      <button
        type="button"
        role="menuitem"
        onclick={() => {
          const entry = menuEntry;
          menu = null;
          if (entry) openExtractDialog(entry);
        }}>{$t("extract")}</button
      >
    {/if}
    {#if !menuEntry.isDir && selectionCount <= 1}
      <button
        type="button"
        role="menuitem"
        onclick={() => {
          const entry = menuEntry;
          menu = null;
          if (entry) void openExternal(entry.path);
        }}>{$t("openExternal")}</button
      >
    {/if}
    <div class="menu-sep"></div>
    {#if selectionCount <= 1}
      <button
        type="button"
        role="menuitem"
        onclick={() => {
          const entry = menuEntry;
          menu = null;
          if (entry) openRenameDialog(entry);
        }}>{$t("rename")} <kbd>F2</kbd></button
      >
    {/if}
    <button
      type="button"
      role="menuitem"
      onclick={() => {
        menu = null;
        copySelection(false);
      }}>{$t("copy")} {selectionCount > 1 ? `(${selectionCount})` : ""} <kbd>Ctrl+C</kbd></button
    >
    <button
      type="button"
      role="menuitem"
      onclick={() => {
        menu = null;
        copySelection(true);
      }}>{$t("cut")} {selectionCount > 1 ? `(${selectionCount})` : ""} <kbd>Ctrl+X</kbd></button
    >
    {#if clipboard}
      <button
        type="button"
        role="menuitem"
        onclick={() => {
          menu = null;
          void pasteClipboard();
        }}>{$t("paste")} <kbd>Ctrl+V</kbd></button
      >
    {/if}
    <button
      type="button"
      role="menuitem"
      onclick={() => {
        const entries = selectedEntries;
        menu = null;
        openDeleteDialog(entries);
      }}>{$t("delete")} {selectionCount > 1 ? `(${selectionCount})` : ""} <kbd>Del</kbd></button
    >
    <div class="menu-sep"></div>
    <button
      type="button"
      role="menuitem"
      onclick={() => openNewFolderDialog()}
      >{$t("newFolder")} <kbd>Ctrl+Shift+N</kbd></button
    >
  </div>
{/if}

{#if dialog}
  <div
    class="modal-backdrop"
    role="presentation"
    onclick={() => {
      if (!dialogBusy) dialog = null;
    }}
  >
    <div
      class="modal"
      role="dialog"
      aria-modal="true"
      tabindex="-1"
      onclick={(event) => event.stopPropagation()}
      onkeydown={(event) => {
        if (event.key === "Escape" && !dialogBusy) dialog = null;
      }}
    >
      {#if dialog.kind === "extract"}
        <h3>{$t("extractTitle")}</h3>
        {#if dialog.result}
          <p>{$t("extracted", { files: dialog.result.files })}</p>
          <p class="meta extract-path">{dialog.result.dest}</p>
          <div class="actions">
            <button type="button" class="primary" onclick={openExtractedResult}>
              {$t("openExtracted")}
            </button>
            <button type="button" onclick={() => (dialog = null)}>{$t("close")}</button>
          </div>
        {:else}
          <p class="meta">{dialog.entry.name}</p>
          {#if dialogBusy}
            <div class="progress">
              <div
                class="progress-fill"
                class:indeterminate={extractPercent === null}
                style={extractPercent === null ? "" : `width: ${extractPercent}%`}
              ></div>
            </div>
            <p class="meta progress-label">
              {#if !extractProgress}
                {$t("extracting")}
              {:else}
                {#if extractPercent !== null}{extractPercent}% ·{" "}{/if}{$t(
                  "filesProgress",
                  {
                    done: extractProgress.done_files,
                    total: extractProgress.total_files,
                  },
                )}
              {/if}
            </p>
          {/if}
          <label class="field"
            >{$t("extractTo")}
            <input bind:value={dialogValue} onkeydown={dialogKeydown} />
          </label>
          <div class="actions">
            <button
              type="button"
              disabled={dialogBusy}
              onclick={openExtractFolderDialog}>{$t("createFolder")}</button
            >
            <button
              type="button"
              disabled={dialogBusy}
              onclick={() => void browseForDir()}>{$t("browse")}</button
            >
            <button
              type="button"
              class="primary"
              disabled={dialogBusy}
              onclick={() => void runExtract()}
            >
              {dialogBusy ? $t("extracting") : $t("extract")}
            </button>
            <button
              type="button"
              disabled={dialogBusy}
              onclick={() => (dialog = null)}>{$t("cancel")}</button
            >
          </div>
        {/if}
      {:else if dialog.kind === "extractFolder"}
        <h3>{$t("createFolder")}</h3>
        <p class="meta extract-path">{dialog.parent}</p>
        <label class="field"
          >{$t("newFolder")}
          <input bind:value={dialogValue} onkeydown={dialogKeydown} />
        </label>
        <div class="actions">
          <button
            type="button"
            class="primary"
            disabled={dialogBusy}
            onclick={() => void runExtractFolder()}
          >
            {$t("createFolder")}
          </button>
          <button type="button" onclick={() => (dialog = null)}>{$t("cancel")}</button>
        </div>
      {:else if dialog.kind === "rename"}
        <h3>{$t("rename")}</h3>
        <label class="field"
          >{$t("rename")}
          <input bind:value={dialogValue} onkeydown={dialogKeydown} />
        </label>
        <div class="actions">
          <button type="button" class="primary" disabled={dialogBusy} onclick={() => void runRename()}>
            {$t("save")}
          </button>
          <button type="button" onclick={() => (dialog = null)}>{$t("cancel")}</button>
        </div>
      {:else if dialog.kind === "newFolder"}
        <h3>{$t("newFolder")}</h3>
        <label class="field"
          >{$t("newFolder")}
          <input bind:value={dialogValue} onkeydown={dialogKeydown} />
        </label>
        <div class="actions">
          <button
            type="button"
            class="primary"
            disabled={dialogBusy}
            onclick={() => void runNewFolder()}
          >
            {$t("save")}
          </button>
          <button type="button" onclick={() => (dialog = null)}>{$t("cancel")}</button>
        </div>
      {:else if dialog.kind === "delete"}
        {#if dialog.entries.length > 1}
          <h3>{$t("deleteTitleMany")}</h3>
          <p>{$t("deleteCount", { count: dialog.entries.length })} · {$t("deleteHint")}</p>
        {:else}
          <h3>{$t("deleteTitle", { name: dialog.entries[0]?.name ?? "" })}</h3>
          <p>{$t("deleteHint")}</p>
        {/if}
        <div class="actions">
          <button
            type="button"
            class="primary danger"
            disabled={dialogBusy}
            onclick={() => void runDelete()}
          >
            {$t("delete")}
          </button>
          <button type="button" onclick={() => (dialog = null)}>{$t("cancel")}</button>
        </div>
      {/if}
      {#if dialogError}
        <p class="error">{dialogError}</p>
      {/if}
    </div>
  </div>
{/if}
