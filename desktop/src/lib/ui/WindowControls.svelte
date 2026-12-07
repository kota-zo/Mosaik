<script lang="ts">
  // The window's own buttons (the window has no system title bar, as Apple's apps draw theirs).
  import { getCurrentWindow } from "@tauri-apps/api/window";
  import { inTauri } from "../engine/transport";
  import { t } from "../i18n";

  const w = inTauri ? getCurrentWindow() : null;
  let maximized = $state(false);

  $effect(() => {
    if (!w) return;
    w.isMaximized().then((v) => (maximized = v));
    const un = w.onResized(() => w.isMaximized().then((v) => (maximized = v)));
    return () => {
      un.then((f) => f());
    };
  });
</script>

<div class="controls">
  <button title={t("Minimize")} aria-label={t("Minimize")} onclick={() => w?.minimize()}>
    <svg width="10" height="10" viewBox="0 0 10 10"><path d="M1 5h8" stroke="currentColor" stroke-width="1.2" /></svg>
  </button>
  <button title={t("Maximize")} aria-label={t("Maximize")} onclick={() => w?.toggleMaximize()}>
    {#if maximized}
      <svg width="10" height="10" viewBox="0 0 10 10" fill="none" stroke="currentColor" stroke-width="1.1"><rect x="1.5" y="3" width="5.5" height="5.5" rx="1" /><path d="M3 1.5h4.5a1 1 0 0 1 1 1V7" /></svg>
    {:else}
      <svg width="10" height="10" viewBox="0 0 10 10" fill="none" stroke="currentColor" stroke-width="1.1"><rect x="1.5" y="1.5" width="7" height="7" rx="1.2" /></svg>
    {/if}
  </button>
  <button class="close" title={t("Close")} aria-label={t("Close")} onclick={() => w?.close()}>
    <svg width="10" height="10" viewBox="0 0 10 10"><path d="M1.5 1.5l7 7M8.5 1.5l-7 7" stroke="currentColor" stroke-width="1.2" /></svg>
  </button>
</div>

<style>
  .controls {
    display: flex;
    gap: 6px;
    -webkit-app-region: no-drag;
  }
  button {
    width: 26px;
    height: 26px;
    border-radius: 50%;
    display: flex;
    align-items: center;
    justify-content: center;
    color: var(--text-2);
    background: var(--fill);
    transition: background 0.15s, color 0.15s;
  }
  button:hover {
    background: var(--fill-strong);
    color: var(--text);
  }
  button.close:hover {
    background: var(--red);
    color: #fff;
  }
</style>
