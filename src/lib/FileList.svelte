<script lang="ts">
  import ArchiveIcon from "./ArchiveIcon.svelte";
  import FolderIcon from "./FolderIcon.svelte";
  import { formatSize } from "./format";
  import { t } from "./i18n";
  import { archiveKind, thumbUrl } from "./list";
  import type { Entry, SelectModifiers } from "./types";

  const OVERSCAN = 8;

  let {
    entries,
    selected,
    marked,
    iconSize = 20,
    pageRows = $bindable(1),
    onselect,
    onactivate,
    onmenu,
    onhover,
    onhoverend,
    onlistscroll,
  }: {
    entries: Entry[];
    selected: number;
    marked: Set<string>;
    iconSize?: number;
    /// Сколько строк помещается в окне: шаг PgUp/PgDn в родителе.
    pageRows?: number;
    onselect: (index: number, modifiers: SelectModifiers) => void;
    onactivate: (entry: Entry) => void;
    onmenu: (index: number, event: MouseEvent) => void;
    onhover: (entry: Entry, event: MouseEvent) => void;
    onhoverend: (entry: Entry) => void;
    onlistscroll: () => void;
  } = $props();

  const rowHeight = $derived(Math.max(28, iconSize + 8));
  const iconFont = $derived(Math.max(12, Math.round(iconSize * 0.8)));

  let viewport = $state<HTMLDivElement | null>(null);
  let scrollTop = $state(0);
  let viewportHeight = $state(0);
  /// Пока идёт прокрутка, новые миниатюры не грузим: в папке с тысячами
  /// 1080p-картинок каждый экран — это десятки полных декодов.
  let scrolling = $state(false);
  let scrollTimer: ReturnType<typeof setTimeout> | null = null;
  /// Уже показанные миниатюры не прячем при начале прокрутки.
  const shownThumbs = new Set<string>();

  function onScroll(event: Event) {
    scrollTop = (event.currentTarget as HTMLElement).scrollTop;
    onlistscroll();
    if (!scrolling) scrolling = true;
    if (scrollTimer) clearTimeout(scrollTimer);
    scrollTimer = setTimeout(() => {
      scrollTimer = null;
      scrolling = false;
    }, 150);
  }

  const range = $derived.by(() => {
    const first = Math.max(0, Math.floor(scrollTop / rowHeight) - OVERSCAN);
    const count = Math.ceil(viewportHeight / rowHeight) + OVERSCAN * 2;
    return { start: first, end: Math.min(entries.length, first + count) };
  });

  const visible = $derived(entries.slice(range.start, range.end));

  $effect(() => {
    const element = viewport;
    if (!element) return;
    const observer = new ResizeObserver(() => {
      viewportHeight = element.clientHeight;
    });
    observer.observe(element);
    viewportHeight = element.clientHeight;
    return () => observer.disconnect();
  });

  $effect(() => {
    viewportHeight;
    rowHeight;
    pageRows = Math.max(1, Math.floor(viewportHeight / rowHeight) - 1);
  });

  $effect(() => {
    viewportHeight;
    rowHeight;
    const element = viewport;
    if (!element || selected < 0) return;
    const top = selected * rowHeight;
    if (top < element.scrollTop) {
      element.scrollTop = top;
    } else if (top + rowHeight > element.scrollTop + element.clientHeight) {
      element.scrollTop = top + rowHeight - element.clientHeight;
    }
  });

  function icon(entry: Entry): string {
    if (entry.isDir) return "▸";
    switch (entry.ext) {
      case "png":
      case "jpg":
      case "jpeg":
      case "gif":
      case "webp":
      case "svg":
      case "avif":
      case "rpgmvp":
      case "bgb":
        return "▧";
      case "pdf":
      case "doc":
      case "docx":
      case "odt":
      case "rtf":
        return "▤";
      case "ppt":
      case "pptx":
      case "odp":
        return "▥";
      case "csv":
      case "tsv":
      case "xlsx":
      case "xls":
      case "ods":
        return "▦";
      case "html":
      case "htm":
        return "◫";
      case "ttf":
      case "otf":
      case "woff":
      case "woff2":
        return "A";
      case "mp4":
      case "webm":
      case "mkv":
      case "mov":
      case "avi":
      case "m4v":
        return "▶";
      case "mp3":
      case "wav":
      case "ogg":
        return "♪";
      default:
        return "·";
    }
  }
</script>

<div
  class="file-list"
  role="listbox"
  tabindex="-1"
  bind:this={viewport}
  onscroll={onScroll}
>
  <div class="list-inner" style={`height: ${entries.length * rowHeight}px`}>
    {#each visible as entry, offset (entry.path)}
      {@const index = range.start + offset}
      {@const archive = archiveKind(entry)}
      {@const thumb = thumbUrl(entry, iconSize * 2)}
      <div
        class="row"
        class:selected={marked.has(entry.path)}
        class:cursor={index === selected}
        style={`top: ${index * rowHeight}px; height: ${rowHeight}px; grid-template-columns: ${iconSize}px 1fr auto;`}
        role="option"
        aria-selected={marked.has(entry.path)}
        tabindex="-1"
        title={entry.path}
        onclick={(event) => {
          // Строка не должна удерживать DOM-фокус: иначе WebKit рисует
          // вокруг неё кольцо, и кажется, что выбраны две строки.
          (event.currentTarget as HTMLElement).blur();
          onselect(index, {
            shift: event.shiftKey,
            ctrl: event.ctrlKey || event.metaKey,
          });
        }}
        ondblclick={() => onactivate(entry)}
        oncontextmenu={(event) => onmenu(index, event)}
        onmouseenter={(event) => onhover(entry, event)}
        onmouseleave={() => onhoverend(entry)}
        onkeydown={(event) => {
          if (event.key === "Enter") onselect(index, { shift: false, ctrl: false });
        }}
      >
        {#if entry.isDir}
          <button
            class="icon folder-toggle"
            type="button"
            style={`width: ${iconSize}px; height: ${iconSize}px`}
            title={$t("openFolder")}
            onclick={(event) => {
              event.stopPropagation();
              onactivate(entry);
            }}
            ondblclick={(event) => event.stopPropagation()}
          >
            <FolderIcon nested={entry.hasSubdirs} />
          </button>
        {:else if thumb && (!scrolling || shownThumbs.has(entry.path))}
          <img
            class="thumb"
            src={thumb}
            alt=""
            style={`width: ${iconSize}px; height: ${iconSize}px`}
            draggable="false"
            onload={() => shownThumbs.add(entry.path)}
            onerror={(event) => {
              (event.currentTarget as HTMLImageElement).style.visibility = "hidden";
            }}
          />
        {:else if archive}
          <span class="icon icon-archive">
            <ArchiveIcon kind={archive} size={iconSize} />
          </span>
        {:else}
          <span class="icon" style={`font-size: ${iconFont}px`}>{icon(entry)}</span>
        {/if}
        <span class="name">{entry.name}</span>
        <span class="size">{entry.isDir ? "" : formatSize(entry.size)}</span>
      </div>
    {/each}
  </div>
</div>
