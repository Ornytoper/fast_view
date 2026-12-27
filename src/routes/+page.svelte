<script lang="ts">
  import { onMount } from "svelte";
  import { listen } from "@tauri-apps/api/event";
  import { open as openDialog } from "@tauri-apps/plugin-dialog";
  import { getCurrentWebview } from "@tauri-apps/api/webview";
  import Breadcrumbs from "#lib/Breadcrumbs.svelte";
  import FileList from "#lib/FileList.svelte";
  import ContextMenu from "#lib/ContextMenu.svelte";
  import ConnectServerDialog from "#lib/ConnectServerDialog.svelte";
  import Dialogs from "#lib/Dialogs.svelte";
  import PreviewPane from "#lib/PreviewPane.svelte";
  import StatusBar from "#lib/StatusBar.svelte";
  import {
    allowDialogDir,
    bootstrap,
    clipboardRead,
    clipboardWrite,
    copyPaths,
    createDir,
    cutPaths,
    extractArchive,
    getSettings,
    hexPreview,
    listDir,
    listDrives,
    networkDiscover,
    networkListMounts,
    networkListShares,
    networkMount,
    networkSupportedSchemes,
    networkUnmount,
    openExternal,
    pastePaths,
    prefetch,
    preview as fetchPreview,
    protocolUrl,
    renamePath,
    resolvePath,
    setSettings,
    trashPaths,
    videoPoster,
  } from "#lib/api.ts";
  import { displayPath, parentDir } from "#lib/format.ts";
  import {
    detectLocale,
    locale,
    t,
    type Locale,
  } from "#lib/i18n.ts";
  import {
    ICON_SIZES,
    filterEntries,
    isExtractable,
    isUnity,
    isImage,
    isVideo,
    nearestIconSize,
    sortEntries,
    type SortKey,
  } from "#lib/list.ts";
  import type {
    Entry,
    DiscoveredService,
    DriveInfo,
    ExtractProgress,
    ExtractResult,
    MountHandle,
    NetworkShare,
    NetworkFavorite,
    SelectModifiers,
    OpenRequest,
    PreviewState,
    Settings,
    Dialog,
  } from "#lib/types.ts";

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
  /// Папки, подтверждённые нативным диалогом: бэкенд хранит их
  /// зашифрованными, чтобы «Распаковать» работал и после перезапуска.
  let allowedExtractDirs = $state<string[]>([]);

  /// Разрешён ли путь для распаковки в этой сессии: поддерево папки
  /// на экране или корень, восстановленный из зашифрованного блоба.
  /// Сравнение нормализует verbatim-префикс и разделители: на Windows
  /// пути приходят с `\`, из пикера и диалогов — с `\` и `/` вперемешку.
  function extractPathAllowed(path: string): boolean {
    const norm = (value: string) => displayPath(value).replace(/\\/g, "/");
    if (!path) return false;
    const candidate = norm(path);
    if (
      allowedExtractDirs.some((root) => {
        const base = norm(root);
        return candidate === base || candidate.startsWith(`${base}/`);
      })
    ) {
      return true;
    }
    // Внутри папки на экране распаковка разрешена всегда.
    const current = norm(dir);
    return candidate === current || candidate.startsWith(`${current}/`);
  }
  let clipboard = $state<{ paths: string[]; cut: boolean } | null>(null);
  // Диски Windows: на других ОС список пуст, селектор не рисуется.
  let drives = $state<DriveInfo[]>([]);

  /// Предзагрузка картинки: к моменту Space/стрелки WebKit уже держит её
  /// в кэше, поэтому панель не ждёт декодирования.
  const preloadedImages = new Set<string>();
  const preloadQueue: HTMLImageElement[] = [];
  let preloadTimer: ReturnType<typeof setTimeout> | null = null;

  function preloadImage(path: string) {
    if (preloadedImages.has(path)) return;
    preloadedImages.add(path);
    const image = new Image();
    image.src = protocolUrl(path);
    preloadQueue.push(image);
    while (preloadQueue.length > 6) preloadQueue.shift();
    if (preloadedImages.size > 2000) preloadedImages.clear();
  }
  let menu = $state<{ index: number; x: number; y: number } | null>(null);
  let notice = $state<string | null>(null);
  let noticeTimer: ReturnType<typeof setTimeout> | null = null;

  let dialog = $state<Dialog | null>(null);
  let dialogValue = $state("");
  let dialogPassword = $state("");
  let passwordRequired = $state(false);
  let passwordError = $state<string | null>(null);
  let dialogError = $state<string | null>(null);
  let dialogBusy = $state(false);
  let extractProgress = $state<ExtractProgress | null>(null);
  /// Режим текущего диалога распаковки: архивы и ресурсы Unity3D.
  let extractUnity = $state(false);

  let connectDialogOpen = $state(false);
  let connectPrefill = $state("");
  let connectBusy = $state(false);
  let connectError = $state<string | null>(null);
  let connectShares = $state<NetworkShare[] | null>(null);
  let mountedShares = $state<MountHandle[]>([]);
  let networkFavorites = $state<NetworkFavorite[]>([]);
  /// Папка в процессе чтения: список ещё старый, опасные операции заблокированы.
  let dirLoading = $state(false);
  /// Компьютеры в текущей сети и флаг «платформа умеет обнаружение».
  let networkServices = $state<DiscoveredService[]>([]);
  let discoveringNetwork = $state(false);
  let networkDiscoverySupported = $state(false);
  let networkRequestId = 0;

  const BINARY_CHOICE_KEY = "fastview.binaryChoice";
  /// Шаг PgUp/PgDn по списку файлов, пока FileList не сообщил высоту окна.
  const PAGE_STEP = 10;
  /// Сколько строк видно в списке: обновляет FileList через bind:pageRows.
  let pageRows = $state(1);

  function readBinaryChoice(): Record<string, "open" | "hex"> {
    try {
      const value = sessionStorage.getItem(BINARY_CHOICE_KEY);
      if (!value) return {};
      const parsed: unknown = JSON.parse(value);
      return typeof parsed === "object" && parsed !== null
        ? (parsed as Record<string, "open" | "hex">)
        : {};
    } catch {
      return {};
    }
  }

  /// «Запомнить выбор» живёт по расширению: подтверждение для одного
  /// бинарного файла не должно сниматься с остальных типов.
  let binaryChoice = $state<Record<string, "open" | "hex">>(readBinaryChoice());

  function visible(list: Entry[]): Entry[] {
    const base = showHidden
      ? list
      : list.filter((entry) => !entry.name.startsWith("."));
    // Именно debouncedQuery: список на экране отфильтрован по нему, и
    // индекс строки при навигации должен считаться по тому же набору.
    return sortEntries(filterEntries(base, debouncedQuery), sortKey, sortDesc);
  }

  // Сортировка (дорогая, с localeCompare) отделена от фильтра по поиску:
  // при вводе пересчитывается только дешёвый filter, а не sort всего списка.
  const baseEntries = $derived(
    showHidden
      ? entries
      : entries.filter((entry) => !entry.name.startsWith(".")),
  );
  const sortedEntries = $derived(sortEntries(baseEntries, sortKey, sortDesc));

  // Дебаунс поиска: список фильтруется не на каждый нажатый символ, а после
  // короткой паузы — в каталоге с тысячами записей это заметно дешевле.
  let debouncedQuery = $state("");
  let searchTimer: ReturnType<typeof setTimeout> | null = null;
  $effect(() => {
    // Читаем query синхронно, иначе эффект не перезапускается при вводе.
    const value = query;
    if (searchTimer) clearTimeout(searchTimer);
    searchTimer = setTimeout(() => {
      searchTimer = null;
      if (debouncedQuery === value) return;
      debouncedQuery = value;
      // Список уже пересчитан под новый запрос — курсор и превью
      // должны смотреть на его первую строку, а не на старую.
      resetSelection(0);
      if (!previewOpen) return;
      const first = filtered[0];
      if (first) void openPreviewFor(first);
      else closePreview();
    }, 120);

    return () => {
      if (searchTimer) {
        clearTimeout(searchTimer);
        searchTimer = null;
      }
    };
  });

  const filtered = $derived(filterEntries(sortedEntries, debouncedQuery));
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
  // WebKitGTK не всегда присылает window.blur при переходе фокуса в iframe.
  // Пока открыт HTML-превью, мягко возвращаем фокус из iframe в документ:
  // клавиатура остаётся у списка, мышь и колесо внутри iframe работают.
  $effect(() => {
    const html =
      previewOpen && preview.status === "open" && preview.payload.kind === "html";
    if (!html) return;
    const timer = setInterval(() => {
      const active = document.activeElement;
      if (active instanceof HTMLIFrameElement) active.blur();
    }, 100);
    return () => clearInterval(timer);
  });
  const menuEntry = $derived(
    menu && menu.index >= 0 ? filtered[menu.index] : undefined,
  );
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
    allowedExtractDirs = config.allowedExtractDirs ?? [];
    networkFavorites = config.networkFavorites ?? [];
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
        lastDir: dir,
        networkFavorites,
        allowedExtractDirs,
      }).catch(() => {});
    }, 200);
  }

  type HistoryMode = "push" | "restore";

  /**
   * Стартовая папка: засеивает историю цепочкой предков, чтобы кнопка
   * «Назад» с запомненной папки доходила до корня диска (`D:\`).
   */
  function seedHistory(path: string) {
    const chain: string[] = [];
    let current = path;
    for (;;) {
      const parent = parentDir(current);
      if (!parent || parent === current) break;
      chain.unshift(parent);
      current = parent;
    }
    history = chain;
    // loadDir добавит сам путь поверх цепочки.
    historyIndex = chain.length - 1;
  }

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
  ): Promise<boolean> {
    const id = ++dirRequestId;
    const fromDir = dir;
    listError = null;
    cancelHoverPreload();
    if (previewOpen) closePreview();
    // Пока папка читается, список ещё старый: опасные операции (удаление,
    // переименование, вставка) на это окно блокируются — иначе они сработают
    // по строкам предыдущей папки и будут отклонены бэкендом.
    dirLoading = true;
    try {
      const list = await listDir(path);
      if (id !== dirRequestId) return true;
      entries = list;
      dir = path;
      // Запоминаем последнюю папку: приложение стартует с неё.
      persistSettings();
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
      return true;
    } catch (e) {
      if (id === dirRequestId) {
        listError = String(e);
        return false;
      }
      return true;
    } finally {
      if (id === dirRequestId) dirLoading = false;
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
    // Навигация в полёте: список ещё от старой папки, а бэкенд уже
    // переключился на новую — читали бы мы старую и отменили бы
    // загрузку новой (общий dirRequestId). Пропускаем: свежий список
    // придёт с loadDir, а следующие события watcher'а уже по новой папке.
    if (dirLoading) return;
    // Фиксируем папку на момент старта: если во время чтения ушли в
    // другую папку (или она удалена), результат применять нельзя.
    const targetDir = dir;
    const fallbackPath = current?.path ?? null;
    const openPath = preview.status === "closed" ? null : preview.entry.path;
    const id = ++dirRequestId;
    try {
      const list = await listDir(targetDir);
      if (id !== dirRequestId || targetDir !== dir) return;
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
      if (id === dirRequestId && targetDir === dir) listError = String(e);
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
      if (payload.kind === "mediaUnavailable") {
        preview = { status: "unavailable", entry, payload };
        return;
      }
      if (payload.kind === "unsupported" && payload.binary) {
        const remembered = binaryChoice[entry.ext ?? ""];
        if (remembered === "hex") {
          await openHexFor(entry);
          return;
        }
        if (remembered === "open") {
          if (await requestOpenExternal(entry.path)) closePreview();
          else preview = { status: "confirm", entry, payload };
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
    cancelHoverPreload();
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

    const plain = !modifiers.shift && !modifiers.ctrl;
    if (preview.status !== "closed") {
      // Повторный клик по уже показанному файлу не перезапускает видео.
      if (preview.entry.path !== entry.path) void openPreviewFor(entry);
    } else if (plain && isVideo(entry)) {
      // Клик по видео — запуск без наведения (как Space).
      void openPreviewFor(entry);
    }
  }

  /** Shift+стрелки: диапазон от якоря до нового курсора. */
  function extendSelection(index: number) {
    if (index < 0 || index >= filtered.length) return;
    cancelHoverPreload();
    const from = Math.min(anchor, index);
    const to = Math.max(anchor, index);
    marked = new Set(filtered.slice(from, to + 1).map((entry) => entry.path));
    selected = index;
    if (previewOpen) void openPreviewFor(filtered[index]);
  }

  function select(index: number) {
    if (index < 0 || index >= filtered.length) return;
    cancelHoverPreload();
    resetSelection(index);
    const entry = filtered[index];
    // Стрелки переключают превью только при открытой панели. Видео
    // запускается, если «Автоплей» включён (по умолчанию да).
    if (previewOpen && (!isVideo(entry) || hoverAutoplay)) {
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

  /** Буква диска из пути Windows (`C:\…`, `\\?\C:\…`), иначе пусто. */
  function driveOf(path: string): string {
    const match = /([A-Za-z]):/.exec(path);
    return match ? match[0].toUpperCase() : "";
  }

  function onDriveChange(event: Event) {
    const select = event.currentTarget as HTMLSelectElement;
    select.blur();
    const letter = select.value;
    if (!letter || letter === driveOf(dir)) return;
    navigate(`${letter}\\`);
  }

  function goUp() {
    // parentDir возвращает тот же путь на корне: `/` и диск Windows (`D:`).
    if (!dir) return;
    const parent = parentDir(dir);
    if (parent === dir) return;
    void loadDir(parent);
  }

  /// «Назад» доступно, если есть куда идти по истории или можно подняться
  /// выше (например, после открытия папки через D-Bus/диск).
  const canGoBack = $derived(historyIndex > 0 || (!!dir && parentDir(dir) !== dir));

  async function goBack() {
    if (historyIndex > 0) {
      historyIndex -= 1;
      // Папку из истории могли удалить или переименовать: тогда «Назад»
      // не должен упираться в ENOENT, если у текущей папки есть родитель.
      if (await loadDir(history[historyIndex], undefined, false, "restore")) {
        return;
      }
      // Удаляем несуществующую запись и идём вверх по текущему пути.
      history = history.slice(0, historyIndex);
      historyIndex = history.length - 1;
    }
    // История исчерпана, но родитель есть: «Назад» работает как «Вверх».
    goUp();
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

  /** Открытие потенциально исполняемого файла: подтверждение показывает
   *  бэкенд нативным диалогом (жест пользователя, не вебвью). */
  async function requestOpenExternal(path: string): Promise<boolean> {
    try {
      await openExternal(path);
      return true;
    } catch (error) {
      showNotice(String(error));
      return false;
    }
  }

  function activate(entry: Entry) {
    if (entry.isDir) void loadDir(entry.path);
    else if (isExtractable(entry)) openExtractDialog(entry);
    else if (isUnity(entry)) openExtractDialog(entry, true);
    else void requestOpenExternal(entry.path);
  }

  function rememberChoice(choice: "open" | "hex", entry: Entry) {
    const next = { ...binaryChoice, [entry.ext ?? ""]: choice };
    binaryChoice = next;
    try {
      sessionStorage.setItem(BINARY_CHOICE_KEY, JSON.stringify(next));
    } catch {
      // sessionStorage может быть недоступен — выбор всё равно живёт в памяти.
    }
  }

  async function handleOpen(entry: Entry, remember: boolean) {
    if (remember) rememberChoice("open", entry);
    if (await requestOpenExternal(entry.path)) closePreview();
  }

  function handleHex(entry: Entry, remember: boolean) {
    if (remember) rememberChoice("hex", entry);
    void openHexFor(entry);
  }

  async function handleOpenRequest(request: OpenRequest) {
    // payload приходит по IPC извне (D-Bus/CLI): структуру не доверяем —
    // битое или пустое событие не должно ломать список.
    if (!request || typeof request.path !== "string" || !request.path) return;

    // Сетевые адреса (smb://...) не открываются напрямую: показываем
    // диалог подключения с подставленным адресом (как «Подключение к
    // серверу» в Finder); уже смонтированную шару открываем по пути.
    if (request.isNetwork) {
      openConnectDialog(request.path);
      return;
    }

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
    // Список обновится после дебаунса (см. $effect выше), тогда же
    // сбросится курсор и обновится превью.
    query = value;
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

  /** Наведение только прогревает картинку: видео запускается по Space,
   *  клику или стрелкам при открытой панели. */
  function cancelHoverPreload() {
    if (preloadTimer) {
      clearTimeout(preloadTimer);
      preloadTimer = null;
    }
  }

  function onRowHover(entry: Entry, _event: MouseEvent) {
    if (!isImage(entry)) return;
    if (preloadTimer) clearTimeout(preloadTimer);
    preloadTimer = setTimeout(() => {
      preloadTimer = null;
      preloadImage(entry.path);
    }, 120);
  }

  function onRowHoverEnd(_entry: Entry) {
    cancelHoverPreload();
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
    cancelHoverPreload();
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

  /// Правый клик по пустому месту: своё меню (вставка, новая папка) вместо
  /// нативного «Reload» от webview. В полях ввода нативное меню оставляем —
  /// там работают копирование/вставка текста. Правый клик по строке уже
  /// обработан (defaultPrevented) — не мешаем.
  function onAppContextMenu(event: MouseEvent) {
    if (event.defaultPrevented || isInteractive(event.target)) return;
    if (!dir) return;
    event.preventDefault();
    menu = {
      index: -1,
      x: Math.min(event.clientX, window.innerWidth - 250),
      y: Math.min(event.clientY, window.innerHeight - 180),
    };
  }

  function openConnectDialog(prefill = "") {
    connectPrefill = prefill;
    connectError = null;
    connectShares = null;
    connectDialogOpen = true;
    // Список «Доступно в текущей сети» обновляется при каждом открытии:
    // узлы появляются и исчезают, кэшировать его между вызовами нельзя.
    void refreshNetworkServices();
  }

  async function refreshNetworkServices() {
    const id = ++networkRequestId;
    discoveringNetwork = true;
    try {
      // Первый вызов может прийти раньше, чем ответил onMount: уточняем
      // поддержку ещё раз, чтобы не показать «ничего не найдено» зря.
      if (!networkDiscoverySupported) {
        const schemes = await networkSupportedSchemes().catch(() => []);
        networkDiscoverySupported = schemes.length > 0;
        if (!networkDiscoverySupported) return;
      }
      const services = await networkDiscover();
      // Диалог могли переоткрыть: устаревший ответ не должен затирать
      // более свежий список.
      if (id !== networkRequestId) return;
      networkServices = services;
    } catch {
      if (id === networkRequestId) networkServices = [];
    } finally {
      if (id === networkRequestId) discoveringNetwork = false;
    }
  }

  /// Windows-пользователи часто вводят UNC-путь (`\\server\share`) —
  /// приводим его к форме smb://, которую понимает сетевой слой.
  function normalizeNetworkAddress(value: string): string {
    const trimmed = value.trim();
    // \\?\... — verbatim-форма, её не трогаем.
    if (!/^\\\\[^\\?]/.test(trimmed)) return trimmed;
    const parts = trimmed.replace(/^\\\\/, "").split("\\").filter(Boolean);
    const host = parts.shift() ?? "";
    const path = parts.map((part) => encodeURIComponent(part)).join("/");
    return `smb://${host}/${path}`;
  }

  async function handleConnect(
    url: string,
    username: string,
    domain: string,
    password: string,
    readOnly: boolean,
    insecure: boolean,
  ) {
    url = normalizeNetworkAddress(url);
    // URL без шары (smb://server) — сначала показываем список шар.
    let parsed: URL | null = null;
    try {
      parsed = new URL(url);
    } catch {
      connectError = String($t("invalidUrl"));
      return;
    }
    if (parsed.pathname === "" || parsed.pathname === "/") {
      connectBusy = true;
      connectError = null;
      try {
        // Учётные данные нужны уже для монтирования корня сервера —
        // иначе защищённый сервер не отдаст список шар.
        const shares = await networkListShares(url, {
          username,
          domain,
          password,
        });
        connectShares = shares;
      } catch (e) {
        const message = String(e);
        connectError = message.includes("no shares found")
          ? $t("noShares")
          : message;
      } finally {
        connectBusy = false;
      }
      return;
    }

    connectBusy = true;
    connectError = null;
    try {
      const handle = await networkMount(url, { username, domain, password }, { readOnly, insecure });
      connectDialogOpen = false;
      connectShares = null;
      addNetworkFavorite(url, username, domain, readOnly, insecure);
      mountedShares = await networkListMounts();
      await loadDir(handle.mountPoint);
    } catch (e) {
      connectError = String(e);
    } finally {
      connectBusy = false;
    }
  }

  /// Успешное подключение запоминается в избранном (без пароля).
  function addNetworkFavorite(
    url: string,
    username: string,
    domain: string,
    readOnly: boolean,
    insecure: boolean,
  ) {
    const parsed = new URL(url);
    // Креды, вписанные прямо в URL (smb://user:pass@host), в избранное не
    // попадают: пароль не сохраняем никогда, имя пользователя переносим
    // в отдельное поле.
    if (!username && parsed.username) {
      username = decodeURIComponent(parsed.username);
    }
    if (parsed.username || parsed.password) {
      parsed.username = "";
      parsed.password = "";
      url = parsed.toString();
    }
    const id = networkFavoriteId(url, username);
    if (networkFavorites.some((favorite) => favorite.id === id)) return;
    const host = parsed.host;
    const share = parsed.pathname.replace(/^\//, "").split("/")[0] || "";
    networkFavorites = [
      ...networkFavorites,
      {
        id,
        displayName: share ? `${share} on ${host}` : host,
        url,
        username: username || undefined,
        domain: domain || undefined,
        options: { readOnly, insecure },
      },
    ];
    persistSettings();
  }

  function removeNetworkFavorite(id: string) {
    networkFavorites = networkFavorites.filter((favorite) => favorite.id !== id);
    persistSettings();
  }

  function connectFavorite(favorite: NetworkFavorite) {
    void handleConnect(
      favorite.url,
      favorite.username ?? "",
      favorite.domain ?? "",
      "",
      favorite.options.readOnly,
      favorite.options.insecure,
    );
  }

  /// Стабильный id избранного: url + пользователь.
  function networkFavoriteId(url: string, username: string): string {
    const input = `${url}|${username}`;
    let hash = 5381;
    for (let index = 0; index < input.length; index++) {
      hash = ((hash << 5) + hash + input.charCodeAt(index)) >>> 0;
    }
    return hash.toString(16).padStart(8, "0");
  }

  async function handleUnmount(id: string) {
    try {
      await networkUnmount(id);
      mountedShares = await networkListMounts();
      showNotice($t("unmounted"));
      // Если открытая папка была внутри отключённой шары, список обновится
      // сам на следующей навигации; принудительно перечитываем текущую.
      await refresh();
    } catch (e) {
      showNotice(String(e));
    }
  }

  /// Папка для результата: рядом с исходником, с суффиксом `-assets`.
  /// Для `data.unity3d` внутри `*_Data` берём имя сборки, а не «data».
  function unityStem(entry: Entry): string {
    if (entry.isDir) return `${entry.name}-assets`;
    const stem = entry.name.replace(/\.[^.]+$/, "");
    if (/^data$/i.test(stem)) {
      const parent = parentDir(entry.path);
      const base = parent.slice(
        Math.max(parent.lastIndexOf("/"), parent.lastIndexOf("\\")) + 1,
      );
      if (/_data$/i.test(base)) {
        return `${base.replace(/_data$/i, "")}-assets`;
      }
    }
    return `${stem}-assets`;
  }

  function openExtractDialog(entry: Entry, unity = false) {
    menu = null;
    dialogError = null;
    dialogBusy = false;
    extractProgress = null;
    dialogPassword = "";
    passwordRequired = false;
    passwordError = null;
    extractUnity = unity;
    const stem = unity ? unityStem(entry) : entry.name.replace(/\.[^.]+$/, "");
    // Прошлый путь подставляем, только если он разрешён в этой сессии
    // (восстановлен из зашифрованного блоба или внутри текущей папки):
    // иначе «Распаковать» сразу даёт ошибку вместо работы. Для Unity не
    // подставляем: там рядом с игрой создаётся своя папка с ассетами, и
    // свалка из разных сборок в одном каталоге никому не нужна.
    const remembered =
      !unity && extractPathAllowed(lastExtractDir) ? lastExtractDir : "";
    dialogValue =
      remembered || `${displayPath(parentDir(entry.path))}/${stem}`;
    dialog = { kind: "extract", entry, result: null, unity };
  }

  function openExtractFolderDialog() {
    if (dialog?.kind !== "extract") return;
    const parent =
      dialogValue.trim() || displayPath(parentDir(dialog.entry.path));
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
      const created = await createDir(dialog.parent, name);
      dialog = { kind: "extract", entry: dialog.entry, result: null, unity: extractUnity };
      dialogValue = displayPath(created);
    } catch (error) {
      dialogError = String(error);
      // Родитель мог оказаться вне разрешённых корней — предлагаем
      // выбрать папку нативным диалогом (он разрешает путь).
      if (String(error).includes("path outside opened folder")) {
        void browseForDir();
      }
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
      // Нативный пикер на Linux/GTK иногда возвращает фокус окну, а не
      // webview: без этого PgUp/PgDn не работают до первого клика.
      await getCurrentWebview().setFocus().catch(() => {});
      if (typeof selectedPath === "string") {
        // Нативный диалог — жест пользователя: путь разрешается сразу;
        // бэкенд сохранит его в зашифрованном блобе настроек.
        const raw = await allowDialogDir(selectedPath).catch(() => null);
        const allowed = raw ? displayPath(raw) : null;
        if (allowed) {
          dialogValue = allowed;
          if (!allowedExtractDirs.includes(allowed)) {
            allowedExtractDirs = [...allowedExtractDirs, allowed];
            persistSettings();
          }
        } else {
          dialogValue = selectedPath;
        }
      }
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
    const password = passwordRequired ? dialogPassword : "";
    try {
      const result = await extractArchive(
        entry.path,
        target || undefined,
        password || undefined,
      );
      // Цель Unity-распаковки не запоминаем как «последнюю папку архива».
      if (!extractUnity) {
        lastExtractDir = displayPath(result.dest);
        persistSettings();
      }
      dialog = { kind: "extract", entry, result, unity: extractUnity };
      passwordRequired = false;
      dialogPassword = "";
      passwordError = null;
      void refresh();
    } catch (error) {
      const message = String(error);
      if (message === "archive-password-required") {
        // Архив зашифрован: показываем поле пароля в том же диалоге.
        passwordRequired = true;
        passwordError = null;
        dialogError = null;
      } else if (message === "archive-password-wrong") {
        passwordRequired = true;
        passwordError = $t("wrongPassword");
        dialogError = null;
      } else {
        dialogError = message;
      }
    } finally {
      dialogBusy = false;
      extractProgress = null;
    }
  }

  function openExtractedResult() {
    if (dialog?.kind !== "extract" || !dialog.result) return;
    // Открываем распакованную папку внутри fastview, а не во внешнем
    // файловом менеджере. Папка уже в списке разрешённых корней
    // (extract_archive добавляет её).
    const dest = dialog.result.dest;
    dialog = null;
    void loadDir(dest);
  }

  /// Результат распаковки закрывается сам: кликать «Закрыть» после каждого
  /// архива лишняя работа. Сначала результат на пару секунд виден
  /// («Извлечено файлов: N»), потом попап исчезает. Действует и для архива,
  /// и для распаковки Unity — обе ветки кладут result в один диалог.
  /// Таймер снимается, если пользователь успел открыть папку или закрыть
  /// попап руками, а также если распаковка пошла по новой (result снова null).
  const extractResultCloseMs = 2000;
  $effect(() => {
    const result = dialog?.kind === "extract" ? dialog.result : null;
    if (!result) return;
    const timer = setTimeout(() => {
      if (dialog?.kind === "extract" && dialog.result === result) dialog = null;
    }, extractResultCloseMs);
    return () => clearTimeout(timer);
  });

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
      const created = await createDir(dir, dialogValue);
      dialog = null;
      showNotice($t("folderCreated"));
      await refresh();
      // Курсор — на созданную папку, чтобы её можно было сразу переименовать
      // или войти в неё Enter'ом.
      const index = filtered.findIndex((entry) => entry.path === created);
      if (index >= 0) select(index);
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
    // Страховка гонки: все удаляемые пути обязаны лежать в папке,
    // которая сейчас на экране, иначе бэкенд их честно отклонит.
    // Сравнение без хвостовых разделителей: `D:\Games` и `D:\Games\`
    // это одна и та же папка (так делаются пути из крошек/истории).
    const strip = (path: string) => path.replace(/[\\/]+$/, "");
    const current = strip(dir);
    const stale = dialog.entries.filter(
      (entry) => strip(parentDir(entry.path)) !== current,
    );
    if (stale.length > 0 || dirLoading) {
      dialogError = $t("staleSelection");
      return;
    }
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

  async function copySelection(cut: boolean) {
    const entries = selectedEntries;
    if (!entries.length) return;
    const paths = entries.map((entry) => entry.path);
    clipboard = { paths, cut };
    // Папку копирования/вырезания фиксирует бэкенд: вставка затем работает
    // и после перехода в папку назначения, а не только там, где выбрали.
    try {
      await (cut ? cutPaths(paths) : copyPaths(paths));
    } catch (error) {
      clipboard = null;
      showNotice(String(error));
      return;
    }
    showNotice(
      entries.length === 1
        ? $t(cut ? "cutDone" : "copied", { name: entries[0].name })
        : $t(cut ? "cutMany" : "copiedMany", { count: entries.length }),
    );
  }

  async function pasteClipboard() {
    if (!clipboard || !dir) return;
    // Во время загрузки папки вставка уйдёт не в ту папку, что на экране.
    if (dirLoading) return;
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

  /** Подтверждение запуска исполняемого файла показывает бэкенд нативным
   *  диалогом, поэтому здесь остаётся только маршрутизация диалогов UI. */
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
    hoverAutoplay = !hoverAutoplay;
    persistSettings();
  }

  function focusSearch() {
    searchInput?.focus();
    searchInput?.select();
  }

  function onSearchKeydown(event: KeyboardEvent) {
    const direction = pageDirection(event);
    if (direction) {
      event.preventDefault();
      (event.currentTarget as HTMLInputElement).blur();
      if ((event.ctrlKey || event.metaKey) && previewOpen) {
        scrollPreview(direction);
      } else {
        pageList(direction, event.shiftKey);
      }
      return;
    }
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
    const el =
      previewBody ??
      document.querySelector<HTMLElement>(".preview .body");
    if (!el) return;
    el.scrollBy({ top: direction * el.clientHeight * 0.9 });
  }

  /** Фокус в текстовом поле: там PgUp/PgDn должны двигать каретку. */
  function isTextEntry(target: EventTarget | null): boolean {
    return (
      target instanceof HTMLElement &&
      target.closest("input, textarea, select, [contenteditable]") !== null
    );
  }

  function isInteractive(target: EventTarget | null): boolean {
    return (
      target instanceof HTMLElement &&
      target.closest("button, input, textarea, select, [contenteditable]") !== null
    );
  }

  /** Направление PageUp/PageDown. `event.key` — запасной путь для раскладок
   *  и клавиатур, где code приходит как Numpad9/Numpad3 и т.п. */
  function pageDirection(event: KeyboardEvent): 1 | -1 | 0 {
    if (event.key === "PageDown" || event.code === "PageDown") return 1;
    if (event.key === "PageUp" || event.code === "PageUp") return -1;
    return 0;
  }

  /** Сдвиг курсора на видимую страницу списка. */
  function pageList(direction: 1 | -1, extend = false) {
    const step = Math.max(1, pageRows || PAGE_STEP);
    const target = Math.max(
      0,
      Math.min(filtered.length - 1, selected + direction * step),
    );
    if (extend) extendSelection(target);
    else select(target);
  }

  /**
   * PgUp/PgDn в capture-фазе: нативные медиа-контролы WebKit умеют
   * останавливать всплытие клавиш, поэтому bubble-обработчик до них не
   * доходит. В полях ввода клавиши остаются за кареткой.
   */
  function onPageKeyCapture(event: KeyboardEvent) {
    const direction = pageDirection(event);
    if (!direction || event.defaultPrevented) return;
    if (dialog || menu || connectDialogOpen) return;
    if (isTextEntry(event.target)) return;

    event.preventDefault();
    event.stopPropagation();
    if ((event.ctrlKey || event.metaKey) && previewOpen) {
      scrollPreview(direction);
      return;
    }
    pageList(direction, event.shiftKey);
  }

  /// Вставка текста в поле из пункта меню macOS: клик по нативному меню —
  /// не жест для webview, поэтому execCommand('paste') и Clipboard API
  /// могут быть отклонены. Основной путь — чтение pasteboard в Rust.
  async function pasteIntoInput(input: HTMLInputElement) {
    try {
      const text = await clipboardRead();
      if (text) insertIntoInput(input, text);
      return;
    } catch {
      // arboard недоступен (не macOS) — пробуем нативные пути webview.
    }
    if (document.execCommand("paste")) return;
    try {
      const text = await navigator.clipboard.readText();
      if (text) insertIntoInput(input, text);
    } catch {
      showNotice($t("pasteShortcutHint"));
    }
  }

  /// Вставляет текст на место выделения и держит каретку после него:
  /// без setSelectionRange каретка остаётся в конце старого значения.
  function insertIntoInput(input: HTMLInputElement, text: string) {
    const start = input.selectionStart ?? input.value.length;
    const end = input.selectionEnd ?? input.value.length;
    input.value = input.value.slice(0, start) + text + input.value.slice(end);
    const caret = start + text.length;
    input.setSelectionRange(caret, caret);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  }

  /// Copy/Cut текста из поля через бэкенд: execCommand('copy'/'cut') из
  /// обработчика меню-события WKWebView тоже может быть отклонён.
  async function copyFromInput(input: HTMLInputElement, cut: boolean) {
    const start = input.selectionStart;
    const end = input.selectionEnd;
    if (start === null || end === null || start === end) return;
    try {
      await clipboardWrite(input.value.slice(start, end));
    } catch (error) {
      if (!document.execCommand(cut ? "cut" : "copy")) {
        showNotice(String(error));
        return;
      }
    }
    if (!cut) return;
    input.value = input.value.slice(0, start) + input.value.slice(end);
    input.setSelectionRange(start, start);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  }

  function onKeydown(event: KeyboardEvent) {
    if (isInteractive(event.target)) return;
    if (dialog || menu) {
      if (event.code === "Escape") {
        event.preventDefault();
        dialog = null;
        menu = null;
      }
      return;
    }

    if (connectDialogOpen) {
      if (event.code === "Escape") {
        event.preventDefault();
        connectDialogOpen = false;
      }
      return;
    }

    if (event.code === "F2" && current && !dirLoading) {
      event.preventDefault();
      openRenameDialog(current);
      return;
    }

    if (event.code === "Delete" && selectedEntries.length && !dirLoading) {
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
        else select(selected + 1);
        break;
      case "ArrowUp":
      case "ArrowLeft":
        event.preventDefault();
        if (event.shiftKey) extendSelection(selected - 1);
        else select(selected - 1);
        break;
      case "Home":
        event.preventDefault();
        if (event.shiftKey) extendSelection(0);
        else select(0);
        break;
      case "End":
        event.preventDefault();
        if (event.shiftKey) extendSelection(filtered.length - 1);
        else select(filtered.length - 1);
        break;
      case "Backspace":
        event.preventDefault();
        // Cmd+Delete (macOS) / Ctrl+Backspace: удалить выделенное, как в
        // Finder. На клавиатурах Mac Delete — это Backspace по коду.
        if ((event.metaKey || event.ctrlKey) && selectedEntries.length && !dirLoading) {
          openDeleteDialog(selectedEntries);
        } else {
          goUp();
        }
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

    // PgUp/PgDn — в capture-фазе, чтобы их не перехватывали нативные
    // медиа-контролы WebKit.
    const onPageKey = (event: KeyboardEvent) => onPageKeyCapture(event);
    window.addEventListener("keydown", onPageKey, true);

    // HTML-превью в iframe забирает фокус в отдельный документ, и keydown
    // перестаёт доходить до окна. Возвращаем фокус в родительский документ
    // (мышь и колесо внутри iframe продолжают работать).
    const onWindowBlur = () => {
      const active = document.activeElement;
      if (!(active instanceof HTMLIFrameElement)) return;
      setTimeout(() => {
        if (document.activeElement === active) active.blur();
      }, 0);
    };
    window.addEventListener("blur", onWindowBlur);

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

    // Пункты Edit-меню macOS (клик мышью и Cmd+X/C/V/A — ускорители
    // перехватываются меню до webview): в поле ввода команды идут через
    // буфер обмена бэкенда, в списке файлов — как раньше по keydown.
    const unlistenMenu = listen<string>("app-menu", (event) => {
      const active = document.activeElement;
      if (isInteractive(active)) {
        // Фокус в поле ввода: эмулируем нативные текстовые команды.
        if (
          (event.payload === "copy" || event.payload === "cut") &&
          active instanceof HTMLInputElement
        ) {
          void copyFromInput(active, event.payload === "cut");
        } else if (event.payload === "selectAll" && active instanceof HTMLInputElement) {
          active.select();
        } else if (event.payload === "paste" && active instanceof HTMLInputElement) {
          void pasteIntoInput(active);
        }
        return;
      }
      switch (event.payload) {
        case "copy":
          copySelection(false);
          break;
        case "cut":
          copySelection(true);
          break;
        case "paste":
          void pasteClipboard();
          break;
        case "selectAll":
          selectAll();
          break;
      }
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
        // Обнаружение сети есть только там, где зарегистрирован бэкенд
        // (Linux/GVfs): на macOS и Windows секция не показывается.
        networkSupportedSchemes()
          .then((schemes) => (networkDiscoverySupported = schemes.length > 0))
          .catch(() => {});
        // Диски нужны сразу для селектора; ошибка не мешает запуску.
        listDrives()
          .then((list) => (drives = list))
          .catch(() => {});
        const [initial, config] = await Promise.all([
          bootstrap(),
          getSettings().catch(() => null),
        ]);
        if (config) applySettings(config);
        // Подключённые шары — для панели в шапке; ошибка не мешает запуску.
        void networkListMounts()
          .then((mounts) => (mountedShares = mounts))
          .catch(() => {});
        // Предки стартовой папки в истории: «Назад» поднимается до корня.
        seedHistory(initial.dir);
        // Сетевой адрес из CLI/drag&drop — сразу диалог подключения.
        if (initial.networkUrl) {
          openConnectDialog(initial.networkUrl);
        }
        await loadDir(
          initial.dir,
          initial.networkUrl ? undefined : (initial.file ?? undefined),
          initial.openPreview,
        );
      } catch (e) {
        listError = String(e);
      }
    })();

    return () => {
      window.removeEventListener("keydown", onPageKey, true);
      window.removeEventListener("blur", onWindowBlur);
      if (refreshTimer) clearTimeout(refreshTimer);
      if (prefetchTimer) clearTimeout(prefetchTimer);
      if (saveTimer) clearTimeout(saveTimer);
      if (noticeTimer) clearTimeout(noticeTimer);
      if (preloadTimer) clearTimeout(preloadTimer);
      if (searchTimer) clearTimeout(searchTimer);
      void unlistenOpen.then((off) => off());
      void unlistenClose.then((off) => off());
      void unlistenExtract.then((off) => off());
      void unlistenDir.then((off) => off());
      void unlistenMenu.then((off) => off());
      void unlistenDrop.then((off) => off());
    };
  });
</script>

<svelte:window onkeydown={onKeydown} onmouseup={onMouseUp} oncontextmenu={onAppContextMenu} />

<div class="shell">
  <div class="app" class:with-preview={previewOpen}>
    <header class="list-header">
      <div class="nav-row">
        {#if drives.length > 0}
          <select
            class="drive-select"
            aria-label={$t("drive")}
            title={$t("drive")}
            value={driveOf(dir)}
            onchange={onDriveChange}
          >
            {#each drives as drive (drive.letter)}
              <option value={drive.letter}>
                {drive.label ? `${drive.letter} ${drive.label}` : drive.letter}
              </option>
            {/each}
          </select>
        {/if}
        <div class="nav-buttons">
          <button
            class="nav-btn"
            type="button"
            disabled={!canGoBack}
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
        <button
          class="connect"
          type="button"
          title={$t("connectServer")}
          onclick={(event) => {
            (event.currentTarget as HTMLElement).blur();
            openConnectDialog();
          }}>{$t("connectServer")}</button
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
          disabled={!dir}
          title={$t("newFolder")}
          onclick={(event) => {
            (event.currentTarget as HTMLElement).blur();
            openNewFolderDialog();
          }}>{$t("newFolder")}</button
        >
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
      {#if mountedShares.length > 0}
        <div class="mounts-row">
          {#each mountedShares as share (share.id)}
            <span class="mount-chip" title={share.url}>
              <span class="mount-name">{share.url}</span>
              <button
                type="button"
                class="mount-eject"
                title={$t("unmount")}
                onclick={(event) => {
                  (event.currentTarget as HTMLElement).blur();
                  void handleUnmount(share.id);
                }}>⏏</button
              >
            </span>
          {/each}
        </div>
      {/if}
    </header>    <aside class="list-pane">
      {#if listError}
        <p class="error list-error">{listError}</p>
      {/if}
      <FileList
        entries={filtered}
        {selected}
        {marked}
        {iconSize}
        bind:pageRows
        onselect={selectRow}
        onactivate={activate}
        onmenu={openMenu}
        onhover={onRowHover}
        onhoverend={onRowHoverEnd}
        onlistscroll={cancelHoverPreload}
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
      onunpackunity={(entry) => openExtractDialog(entry, true)}
      ondeletekey={() => openDeleteDialog(selectedEntries)}
      autoplayVideo={hoverAutoplay}
      poster={poster}
    />
  </div>

  <StatusBar entry={current} count={filtered.length} selected={selectionCount} />

  {#if notice}
    <div class="notice">{notice}</div>
  {/if}

</div>

{#if menu}
  <ContextMenu
    {menu}
    entry={menuEntry ?? null}
    {selectionCount}
    {clipboard}
    {selectedEntries}
    onclose={() => (menu = null)}
    onopen={activate}
    onextract={openExtractDialog}
    onunpackunity={(entry) => openExtractDialog(entry, true)}
    onopenExternal={(entry) => void openExternal(entry.path)}
    onrename={openRenameDialog}
    oncopy={() => copySelection(false)}
    oncut={() => copySelection(true)}
    onpaste={() => void pasteClipboard()}
    ondelete={openDeleteDialog}
    onnewFolder={openNewFolderDialog}
  />
{/if}

{#if dialog}
  <Dialogs
    {dialog}
    busy={dialogBusy}
    bind:value={dialogValue}
    error={dialogError}
    progress={extractProgress}
    percent={extractPercent}
    passwordRequired={passwordRequired}
    bind:password={dialogPassword}
    passwordError={passwordError}
    onclose={() => (dialog = null)}
    onsubmit={() => void dialogSubmit()}
    onkeydown={dialogKeydown}
    onopenExtractFolder={openExtractFolderDialog}
    onrunExtractFolder={() => void runExtractFolder()}
    onbrowse={() => void browseForDir()}
    onrunExtract={() => void runExtract()}
    onopenResult={openExtractedResult}
    onrunRename={() => void runRename()}
    onrunNewFolder={() => void runNewFolder()}
    onrunDelete={() => void runDelete()}
  />
{/if}

{#if connectDialogOpen}
  <ConnectServerDialog
    busy={connectBusy}
    error={connectError}
    initialUrl={connectPrefill}
    shares={connectShares}
    favorites={networkFavorites}
    discovered={networkServices}
    discovering={discoveringNetwork}
    discoverySupported={networkDiscoverySupported}
    onrefresh={() => void refreshNetworkServices()}
    onclose={() => (connectDialogOpen = false)}
    onback={() => {
      connectShares = null;
      connectError = null;
    }}
    onpickfavorite={(favorite) => connectFavorite(favorite)}
    ondeletefavorite={(favorite) => removeNetworkFavorite(favorite.id)}
    onsubmit={(url, username, domain, password, readOnly, insecure) =>
      void handleConnect(url, username, domain, password, readOnly, insecure)}
  />
{/if}
