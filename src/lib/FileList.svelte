<script lang="ts">
  import type { Entry } from "./types";

  let {
    entries,
    selected,
    onselect,
  }: {
    entries: Entry[];
    selected: number;
    onselect: (index: number) => void;
  } = $props();

  let listEl = $state<HTMLDivElement | null>(null);

  $effect(() => {
    selected;
    listEl?.querySelector(".row.selected")?.scrollIntoView({ block: "nearest" });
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
        return "▤";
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
        return "▣";
      default:
        return "·";
    }
  }

  function size(bytes: number): string {
    if (bytes < 1024) return `${bytes} B`;
    if (bytes < 1024 ** 2) return `${(bytes / 1024).toFixed(1)} KB`;
    if (bytes < 1024 ** 3) return `${(bytes / 1024 ** 2).toFixed(1)} MB`;
    return `${(bytes / 1024 ** 3).toFixed(1)} GB`;
  }
</script>

<div class="file-list" role="listbox" tabindex="-1" bind:this={listEl}>
  {#each entries as entry, index (entry.path)}
    <div
      class="row"
      class:selected={index === selected}
      role="option"
      aria-selected={index === selected}
      tabindex="-1"
      title={entry.path}
      onclick={() => onselect(index)}
      onkeydown={(event) => {
        if (event.key === "Enter") onselect(index);
      }}
    >
      <span class="icon">{icon(entry)}</span>
      <span class="name">{entry.name}</span>
      <span class="size">{entry.isDir ? "" : size(entry.size)}</span>
    </div>
  {/each}
</div>
