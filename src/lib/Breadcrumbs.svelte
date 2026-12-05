<script lang="ts">
  import { t } from "./i18n";
  import { uncRoot } from "./format";

  let {
    dir,
    onnavigate,
  }: {
    dir: string;
    onnavigate: (path: string) => void;
  } = $props();

  type Crumb = { name: string; path: string };

  const model = $derived.by(() => {
    // Сетевая шара Windows: \\server\share или \\?\UNC\server\share.
    const unc = uncRoot(dir);
    if (unc) {
      const display = unc.root.replace(/^\\\\\?\\UNC\\/i, "\\\\");
      const result: Crumb[] = [{ name: display, path: unc.root }];
      let acc = unc.root;
      for (const part of unc.rest.split("\\").filter(Boolean)) {
        acc += `\\${part}`;
        result.push({ name: part, path: acc });
      }
      return { posixRoot: false, crumbs: result };
    }

    // Windows-путь, включая verbatim-форму `\\?\D:\…` из canonicalize.
    const winRoot = /^(\\\\\?\\[A-Za-z]:\\|[A-Za-z]:\\)/.exec(dir);
    if (winRoot) {
      const root = winRoot[0];
      const result: Crumb[] = [
        { name: root.replace(/^\\\\\?\\/, ""), path: root },
      ];
      let acc = root;
      for (const part of dir.slice(root.length).split("\\").filter(Boolean)) {
        // Без хвостового разделителя: `D:\Games`, а не `D:\Games\` —
        // пути от крошек должны совпадать с путями из листинга.
        acc = acc.endsWith("\\") ? acc + part : `${acc}\\${part}`;
        result.push({ name: part, path: acc });
      }
      return { posixRoot: false, crumbs: result };
    }
    const parts = dir.split("/").filter(Boolean);
    const crumbs: Crumb[] = [];
    let acc = "";
    for (const part of parts) {
      acc += `/${part}`;
      crumbs.push({ name: part, path: acc });
    }
    return { posixRoot: true, crumbs };
  });

  function go(event: MouseEvent, path: string) {
    (event.currentTarget as HTMLElement).blur();
    onnavigate(path);
  }
</script>

<nav class="breadcrumbs" aria-label={$t("path")}>
  {#if model.posixRoot}
    <button class="crumb" title="/" onclick={(event) => go(event, "/")}>/</button>
  {/if}
  {#each model.crumbs as crumb (crumb.path)}
    <span class="sep">›</span>
    <button class="crumb" title={crumb.path} onclick={(event) => go(event, crumb.path)}>
      {crumb.name}
    </button>
  {/each}
</nav>
