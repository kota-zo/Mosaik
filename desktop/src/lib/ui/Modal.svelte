<script lang="ts">
  import { fade, scale } from "svelte/transition";
  import type { Snippet } from "svelte";

  let {
    onclose,
    width = 440,
    title = "",
    children,
    footer,
  }: { onclose: () => void; width?: number; title?: string; children: Snippet; footer?: Snippet } = $props();

  function key(e: KeyboardEvent) {
    if (e.key === "Escape") onclose();
  }
</script>

<svelte:window onkeydown={key} />

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
<div class="scrim" out:fade={{ duration: 140 }} onclick={(e) => e.target === e.currentTarget && onclose()}>
  <div class="sheet glass" out:scale={{ duration: 140, start: 0.96, opacity: 0 }} style="width:min({width}px, calc(100vw - 32px))" role="dialog" aria-modal="true">
    {#if title}
      <header>
        <h2>{title}</h2>
      </header>
    {/if}
    <div class="body">
      {@render children()}
    </div>
    {#if footer}
      <footer>{@render footer()}</footer>
    {/if}
  </div>
</div>

<style>
  .scrim {
    border-radius: var(--r-frame, 0);
    overflow: hidden;
    position: fixed;
    inset: 0;
    background: var(--scrim);
    display: flex;
    align-items: center;
    justify-content: center;
    z-index: 50;
    animation: fade-in 0.22s var(--ease-out);
  }
  .sheet {
    /* Glass, but opaque enough that the chat behind never reads through. */
    background: color-mix(in srgb, var(--card) 97%, transparent);
    backdrop-filter: blur(40px) saturate(180%);
    -webkit-backdrop-filter: blur(40px) saturate(180%);
    border: 0.5px solid var(--glass-border);
    border-radius: 22px;
    box-shadow: var(--shadow);
    max-height: calc(100vh - 48px);
    display: flex;
    flex-direction: column;
    animation: pop-in 0.34s var(--ease-spring);
    overflow: hidden;
  }
  header {
    padding: 18px 20px 6px;
  }
  h2 {
    margin: 0;
    font-size: 15px;
    font-weight: 600;
    text-align: center;
  }
  .body {
    padding: 10px 20px 18px;
    overflow: auto;
  }
  footer {
    display: flex;
    gap: 8px;
    justify-content: flex-end;
    padding: 0 20px 18px;
  }
</style>
