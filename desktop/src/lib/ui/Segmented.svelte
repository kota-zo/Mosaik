<script lang="ts">
  let { options, value = $bindable(), onchange }: { options: { id: string; label: string }[]; value: string; onchange?: (v: string) => void } = $props();
</script>

<div class="seg">
  {#each options as o (o.id)}
    <button
      class:on={value === o.id}
      onclick={() => {
        value = o.id;
        onchange?.(o.id);
      }}>{o.label}</button
    >
  {/each}
</div>

<style>
  .seg {
    display: inline-flex;
    background: var(--fill);
    border-radius: 9px;
    padding: 2px;
    gap: 2px;
  }
  button {
    padding: 4px 12px;
    border-radius: 7px;
    font-size: 12px;
    font-weight: 500;
    color: var(--text);
    transition: background 0.15s;
  }
  button.on {
    background: var(--card);
    box-shadow: 0 1px 3px rgba(0, 0, 0, 0.14);
  }
  :global([data-theme="dark"]) button.on {
    background: #636366;
  }
</style>
