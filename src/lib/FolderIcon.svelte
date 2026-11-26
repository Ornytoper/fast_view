<script lang="ts">
  let { nested }: { nested: boolean } = $props();
</script>

{#if nested}
  <svg
    class="folder-tree"
    viewBox="0 0 24 24"
    xmlns="http://www.w3.org/2000/svg"
    aria-hidden="true"
  >
    <path d="M9 2h3.4l1.4 1.6h5.4A1.6 1.6 0 0 1 20.8 5.2v3.4H9z" fill="#33405a" />
    <path d="M6 5.2h3.4l1.4 1.6h6.4A1.6 1.6 0 0 1 18.8 8.4v3.4H6z" fill="#4b5b7d" />
    <path
      d="M2.2 8.8h3.4l1.6 1.8h13A2 2 0 0 1 22.2 12.6v6.6a2 2 0 0 1-2 2H4.2a2 2 0 0 1-2-2z"
      fill="var(--accent)"
    />
    <path d="M2.2 11.6h20v2.2h-20z" fill="#fff" opacity="0.16" />
  </svg>
{:else}
  <svg
    class="folder-single"
    viewBox="0 0 24 24"
    xmlns="http://www.w3.org/2000/svg"
    aria-hidden="true"
  >
    <path
      d="M2.8 6.4A1.9 1.9 0 0 1 4.7 4.5h4.1l1.7 1.8h6.8a1.9 1.9 0 0 1 1.9 1.9v1.1H2.8z"
      fill="#5b6a8c"
    />
    <path
      d="M2.8 8.7h18.4v8.9a1.9 1.9 0 0 1-1.9 1.9H4.7a1.9 1.9 0 0 1-1.9-1.9z"
      fill="var(--accent)"
    />
    <path d="M2.8 8.7h18.4v2.1H2.8z" fill="#fff" opacity="0.18" />
  </svg>
{/if}
