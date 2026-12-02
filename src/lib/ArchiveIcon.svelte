<script lang="ts">
  import type { ArchiveKind } from "./list";

  let { kind, size = 20 }: { kind: ArchiveKind; size?: number } = $props();

  /// Корпус контейнера и «крышка» различаются цветом по типу: при размере
  /// иконки 20 px цвет читается раньше формы, а форма — раньше подписи,
  /// поэтому ни букв, ни мелкого текста здесь нет.
  const palette: Record<Exclude<ArchiveKind, null>, { lid: string; emblem: string }> = {
    zip: { lid: "#e0a338", emblem: "#e0a338" },
    rar: { lid: "#9a6fe0", emblem: "#9a6fe0" },
    "7z": { lid: "#35a79b", emblem: "#35a79b" },
    pck: { lid: "#4a90d9", emblem: "#4a90d9" },
    rpa: { lid: "#d9608f", emblem: "#d9608f" },
    unity: { lid: "#9aa4bf", emblem: "#dfe4f2" },
    tar: { lid: "#7d879c", emblem: "#98a3b6" },
  };

  const colors = $derived(palette[kind as Exclude<ArchiveKind, null>] ?? palette.tar);
</script>

<svg
  class="archive-icon"
  data-kind={kind}
  viewBox="0 0 24 24"
  width={size}
  height={size}
  xmlns="http://www.w3.org/2000/svg"
  aria-hidden="true"
>
  <!-- корпус -->
  <rect x="3" y="4.6" width="18" height="15" rx="2.6" fill="#2b3142" />
  <!-- крышка -->
  <path d="M3 7.2a2.6 2.6 0 0 1 2.6-2.6h12.8A2.6 2.6 0 0 1 21 7.2v1.4H3z" fill={colors.lid} />

  {#if kind === "zip"}
    <!-- молния -->
    <rect x="10.5" y="10.4" width="3" height="8" rx="1" fill={colors.emblem} />
    <path d="M10.5 12.4h3M10.5 14.6h3M10.5 16.8h3" stroke="#2b3142" stroke-width="0.9" />
  {:else if kind === "rar"}
    <!-- три полосы -->
    <rect x="7" y="10.6" width="10" height="1.7" rx="0.85" fill={colors.emblem} />
    <rect x="7" y="13.4" width="10" height="1.7" rx="0.85" fill={colors.emblem} />
    <rect x="7" y="16.2" width="10" height="1.7" rx="0.85" fill={colors.emblem} />
  {:else if kind === "7z"}
    <!-- семёрка -->
    <path
      d="M7.6 10.8h8.8l-5.2 7.6"
      fill="none"
      stroke={colors.emblem}
      stroke-width="2"
      stroke-linecap="round"
      stroke-linejoin="round"
    />
  {:else if kind === "pck"}
    <!-- гексагон (Godot) -->
    <path
      d="M12 9.8 16.2 12v4.2L12 18.4 7.8 16.2V12z"
      fill="none"
      stroke={colors.emblem}
      stroke-width="1.8"
      stroke-linejoin="round"
    />
  {:else if kind === "rpa"}
    <!-- реплика: визуальная новелла -->
    <path
      d="M7 10.6h10a1.4 1.4 0 0 1 1.4 1.4v3.4a1.4 1.4 0 0 1-1.4 1.4H11l-2.6 2v-2H7a1.4 1.4 0 0 1-1.4-1.4V12A1.4 1.4 0 0 1 7 10.6z"
      fill={colors.emblem}
    />
  {:else if kind === "unity"}
    <!-- куб -->
    <path d="M12 9.2 16.4 11v4.4L12 17.2 7.6 15.4V11z" fill="none" stroke={colors.emblem} stroke-width="1.6" stroke-linejoin="round" />
    <path d="M12 9.2v8M7.6 11l4.4 2.4 4.4-2.4" fill="none" stroke={colors.emblem} stroke-width="1.2" stroke-linejoin="round" />
  {:else}
    <!-- универсальный архив -->
    <rect x="7" y="10.6" width="10" height="1.7" rx="0.85" fill={colors.emblem} />
    <rect x="7" y="13.6" width="10" height="1.7" rx="0.85" fill={colors.emblem} />
    <rect x="7" y="16.6" width="10" height="1.4" rx="0.7" fill={colors.emblem} />
  {/if}
</svg>
