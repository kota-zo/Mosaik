<script lang="ts">
  // A QR code drawn from the engine's own encoder (qr_matrix), so no JS library is needed.
  import { shell } from "../engine/transport";

  let { data, size = 220 }: { data: string; size?: number } = $props();
  let matrix = $state<[number, boolean[]] | null>(null);

  $effect(() => {
    const d = data;
    shell<[number, boolean[]] | null>("qr_matrix", { data: d }).then((m) => (matrix = m));
  });

  let path = $derived.by(() => {
    if (!matrix) return "";
    const [n, dark] = matrix;
    let p = "";
    for (let y = 0; y < n; y++) for (let x = 0; x < n; x++) if (dark[y * n + x]) p += `M${x + 4} ${y + 4}h1v1h-1z`;
    return p;
  });
</script>

<div class="qr" style="width:{size}px;height:{size}px">
  {#if matrix}
    <svg viewBox="0 0 {matrix[0] + 8} {matrix[0] + 8}" width={size} height={size} shape-rendering="crispEdges">
      <rect width="100%" height="100%" fill="#fff" />
      <path d={path} fill="#000" />
    </svg>
  {/if}
</div>

<style>
  .qr {
    border-radius: 14px;
    overflow: hidden;
    background: #fff;
    box-shadow: var(--shadow-soft);
  }
</style>
