<script lang="ts">
  import { onMount } from "svelte";
  import FileList from "$lib/FileList.svelte";
  import PreviewPane from "$lib/PreviewPane.svelte";
  import { initialDir, listDir, openExternal, preview } from "$lib/api";
  import type { Entry, PreviewPayload } from "$lib/types";

  let dir = $state("");
  let entries = $state<Entry[]>([]);
  let selected = $state(0);
  let previewOpen = $state(false);
  let payload = $state<PreviewPayload | null>(null);
  let loading = $state(false);
  let error = $state<string | null>(null);
  let requestId = 0;

  const current = $derived(entries[selected]);

  onMount(async () => {
    try {
      dir = await initialDir();
      entries = await listDir(dir);
    } catch (e) {
      error = String(e);
    }
  });

  async function loadPreview(entry?: Entry) {
    const id = ++requestId;
    payload = null;
    error = null;
    if (!entry || entry.isDir) {
      loading = false;
      return;
    }
    loading = true;
    try {
      const result = await preview(entry.path);
      if (id === requestId) payload = result;
    } catch (e) {
      if (id === requestId) error = String(e);
    } finally {
      if (id === requestId) loading = false;
    }
  }

  function select(index: number) {
    if (index < 0 || index >= entries.length) return;
    selected = index;
    if (previewOpen) void loadPreview(entries[index]);
  }

  function closePreview() {
    previewOpen = false;
    requestId++;
    loading = false;
  }

  function togglePreview() {
    if (!current) return;
    if (previewOpen) {
      closePreview();
      return;
    }
    previewOpen = true;
    void loadPreview(current);
  }

  function onKeydown(event: KeyboardEvent) {
    if (event.target instanceof HTMLInputElement) return;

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
        event.preventDefault();
        select(selected + 1);
        break;
      case "ArrowUp":
        event.preventDefault();
        select(selected - 1);
        break;
      case "Home":
        event.preventDefault();
        select(0);
        break;
      case "End":
        event.preventDefault();
        select(entries.length - 1);
        break;
      case "Enter":
        if (current) {
          event.preventDefault();
          void openExternal(current.path);
        }
        break;
    }
  }
</script>

<svelte:window onkeydown={onKeydown} />

<div class="app" class:with-preview={previewOpen}>
  <aside class="list-pane">
    <header>
      <span class="path" title={dir}>{dir}</span>
      <span class="count">{entries.length}</span>
    </header>
    <FileList {entries} {selected} onselect={select} />
  </aside>

  {#if previewOpen}
    <PreviewPane {loading} {error} {payload} entry={current} />
  {/if}
</div>
