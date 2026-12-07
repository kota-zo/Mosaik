<script lang="ts">
  import { toasts } from "../state/toast.svelte";
</script>

<div class="toasts">
  {#each toasts.list as tst (tst.id)}
    <div class="toast glass" class:error={tst.kind === "error"}>{tst.text}</div>
  {/each}
</div>

<style>
  .toasts {
    position: fixed;
    bottom: 84px;
    left: 50%;
    transform: translateX(-50%);
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 6px;
    z-index: 120;
    pointer-events: none;
  }
  .toast {
    padding: 8px 16px;
    border-radius: 999px;
    background: var(--glass-strong);
    font-size: 13px;
    font-weight: 500;
    max-width: 480px;
    text-align: center;
    animation: pop-in 0.3s var(--ease-spring);
  }
  .toast.error {
    color: var(--red);
  }
</style>
