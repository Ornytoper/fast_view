<script lang="ts">
  import { onMount } from "svelte";
  import { listen } from "@tauri-apps/api/event";
  import Breadcrumbs from "$lib/Breadcrumbs.svelte";
  import FileList from "$lib/FileList.svelte";
  import PreviewPane from "$lib/PreviewPane.svelte";
  import StatusBar from "$lib/StatusBar.svelte";
  import { bootstrap, listDir, openExternal, preview as fetchPreview } from "$lib/api";
  import { parentDir } from "$lib/format";
  import type { Entry, OpenRequest, PreviewState } from "$lib/types";

  let dir = $state("");
  let entries = $state<Entry[]>([]);
  let selected = $state(0);
  let preview = $state<PreviewState>({ status: "closed" });
  let previewBody = $state<HTMLElement | null>(null);
  let listError = $state<string | null>(null);
  let dirRequestId = 0;
  let previewRequestId = 0;

  const current = $derived(entries[selected]);
  const previewOpen = $derived(preview.status !== "closed");

  async function loadDir(path: string, selectPath?: string, openAfter = false) {
    const id = ++dirRequestId;
    listError = null;
    if (previewOpen) closePreview();
    try {
      const list = await listDir(path);
      if (id !== dirRequestId) return;
      entries = list;
      dir = path;
      const index = selectPath
        ? list.findIndex((entry) => entry.path === selectPath)
        : -1;
      selected = index >= 0 ? index : 0;
      const target = list[selected];
      if (openAfter && target && (!selectPath || index >= 0)) {
        void openPreviewFor(target);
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
          reason: "Папка — превью появится на шаге 3",
        },
      };
      return;
    }

    const id = ++previewRequestId;
    preview = { status: "loading", entry };
    try {
      const payload = await fetchPreview(entry.path);
      if (id !== previewRequestId) return;
      preview =
        payload.kind === "unsupported" && payload.binary
          ? { status: "confirm", entry, payload }
          : { status: "open", entry, payload };
    } catch (e) {
      if (id === previewRequestId) {
        preview = { status: "error", entry, message: String(e) };
      }
    }
  }

  function closePreview() {
    previewRequestId++;
    preview = { status: "closed" };
  }

  function select(index: number) {
    if (index < 0 || index >= entries.length) return;
    selected = index;
    if (previewOpen) void openPreviewFor(entries[index]);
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

  function openExternalAndClose(entry: Entry) {
    void openExternal(entry.path);
    closePreview();
  }

  async function handleOpenRequest(request: OpenRequest) {
    const targetDir = request.isDir ? request.path : parentDir(request.path);
    await loadDir(
      targetDir,
      request.isDir ? undefined : request.path,
      request.openPreview,
    );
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
        select(entries.length - 1);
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
    }
  }

  onMount(() => {
    const unlisten = listen<OpenRequest>("open-request", (event) => {
      void handleOpenRequest(event.payload);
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
      void unlisten.then((off) => off());
    };
  });
</script>

<svelte:window onkeydown={onKeydown} />

<div class="shell">
  <div class="app" class:with-preview={previewOpen}>
    <aside class="list-pane">
      <header>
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
      </header>
      {#if listError}
        <p class="error list-error">{listError}</p>
      {/if}
      <FileList {entries} {selected} onselect={select} />
    </aside>

    {#if previewOpen}
      <PreviewPane
        state={preview}
        bind:bodyEl={previewBody}
        onclose={closePreview}
        onopen={openExternalAndClose}
      />
    {/if}
  </div>

  <StatusBar entry={current} count={entries.length} />
</div>
