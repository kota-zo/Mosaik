<script lang="ts">
  // emoji-picker-element (Apache-2.0) with its data shipped in the app (public/emoji), never
  // fetched from a CDN.
  import "emoji-picker-element";
  import { lang } from "../i18n";

  let { onpick, onclose }: { onpick: (e: string) => void; onclose: () => void } = $props();
  let el = $state<HTMLElement>();
  let wrap = $state<HTMLDivElement>();
  const fr = lang === "fr";

  $effect(() => {
    if (!el) return;
    const p = el as any;
    p.dataSource = fr ? "/emoji/fr.json" : "/emoji/en.json";
    p.locale = fr ? "fr" : "en";
    if (fr) import("emoji-picker-element/i18n/fr").then((m) => (p.i18n = m.default));
    const f = (e: any) => onpick(e.detail.unicode);
    el.addEventListener("emoji-click", f);
    return () => el?.removeEventListener("emoji-click", f);
  });
</script>

<svelte:window
  onmousedown={(e) => {
    if (wrap && !wrap.contains(e.target as Node)) onclose();
  }}
  onkeydown={(e) => e.key === "Escape" && onclose()}
/>

<div class="pop glass" bind:this={wrap}>
  <emoji-picker bind:this={el} class={document.documentElement.dataset.theme === "dark" ? "dark" : "light"}></emoji-picker>
</div>

<style>
  .pop {
    position: absolute;
    bottom: 54px;
    right: 8px;
    z-index: 40;
    border-radius: 16px;
    overflow: hidden;
    box-shadow: var(--shadow);
    animation: pop-in 0.24s var(--ease-spring);
  }
  emoji-picker {
    --border-size: 0;
    --background: var(--glass-strong);
    --input-border-radius: 999px;
    --input-padding: 6px 12px;
    --outline-color: var(--blue);
    --indicator-color: var(--blue);
    --num-columns: 9;
    --emoji-size: 1.45rem;
    height: 360px;
    width: 352px;
  }
</style>
