<script lang="ts">
  import { formatSize } from "./format";
  import { t } from "./i18n";
  import { thumbUrl } from "./list";
  import type { Entry } from "./types";

  const ROW_HEIGHT = 28;
  const OVERSCAN = 8;

  let {
    entries,
    selected,
    onselect,
    onactivate,
  }: {
    entries: Entry[];
    selected: number;
    onselect: (index: number) => void;
    onactivate: (entry: Entry) => void;
  } = $props();

  let viewport = $state<HTMLDivElement | null>(null);
  let scrollTop = $state(0);
  let viewportHeight = $state(0);

  const range = $derived.by(() => {
    const first = Math.max(0, Math.floor(scrollTop / ROW_HEIGHT) - OVERSCAN);
    const count = Math.ceil(viewportHeight / ROW_HEIGHT) + OVERSCAN * 2;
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
    const element = viewport;
    if (!element || selected < 0) return;
    const top = selected * ROW_HEIGHT;
    if (top < element.scrollTop) {
      element.scrollTop = top;
    } else if (top + ROW_HEIGHT > element.scrollTop + element.clientHeight) {
      element.scrollTop = top + ROW_HEIGHT - element.clientHeight;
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
        return "▶";
      case "mp3":
      case "wav":
      case "ogg":
        return "♪";
      case "zip":
      case "tar":
      case "gz":
      case "7z":
      case "rar":
        return "▣";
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
  onscroll={(event) => {
    scrollTop = (event.currentTarget as HTMLElement).scrollTop;
  }}
>
  <div class="list-inner" style={`height: ${entries.length * ROW_HEIGHT}px`}>
    {#each visible as entry, offset (entry.path)}
      {@const index = range.start + offset}
      <div
        class="row"
        class:selected={index === selected}
        style={`top: ${index * ROW_HEIGHT}px`}
        role="option"
        aria-selected={index === selected}
        tabindex="-1"
        title={entry.path}
        onclick={() => onselect(index)}
        ondblclick={() => onactivate(entry)}
        onkeydown={(event) => {
          if (event.key === "Enter") onselect(index);
        }}
      >
        {#if entry.isDir}
          <button
            class="icon folder-toggle"
            type="button"
            title={$t("openFolder")}
            onclick={(event) => {
              event.stopPropagation();
              onactivate(entry);
            }}
            ondblclick={(event) => event.stopPropagation()}
          >
            ▸
          </button>
        {:else if thumbUrl(entry)}
          <img
            class="thumb"
            src={thumbUrl(entry)}
            alt=""
            draggable="false"
            onerror={(event) => {
              (event.currentTarget as HTMLImageElement).style.visibility = "hidden";
            }}
          />
        {:else}
          <span class="icon">{icon(entry)}</span>
        {/if}
        <span class="name">{entry.name}</span>
        <span class="size">{entry.isDir ? "" : formatSize(entry.size)}</span>
      </div>
    {/each}
  </div>
</div>
