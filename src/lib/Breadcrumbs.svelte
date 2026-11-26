<script lang="ts">
  import { t } from "./i18n";

  let {
    dir,
    onnavigate,
  }: {
    dir: string;
    onnavigate: (path: string) => void;
  } = $props();

  type Crumb = { name: string; path: string };

  const crumbs = $derived.by<Crumb[]>(() => {
    const parts = dir.split("/").filter(Boolean);
    const result: Crumb[] = [];
    let acc = "";
    for (const part of parts) {
      acc += `/${part}`;
      result.push({ name: part, path: acc });
    }
    return result;
  });

  function go(event: MouseEvent, path: string) {
    (event.currentTarget as HTMLElement).blur();
    onnavigate(path);
  }
</script>

<nav class="breadcrumbs" aria-label={$t("path")}>
  <button class="crumb" title="/" onclick={(event) => go(event, "/")}>/</button>
  {#each crumbs as crumb (crumb.path)}
    <span class="sep">›</span>
    <button class="crumb" title={crumb.path} onclick={(event) => go(event, crumb.path)}>
      {crumb.name}
    </button>
  {/each}
</nav>
