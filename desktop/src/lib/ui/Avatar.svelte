<script lang="ts">
  import { mediaSrc } from "../engine/networks";
  import { colorFor, initials } from "../util/preview";
  import NetworkGlyph from "./NetworkGlyph.svelte";

  let {
    name = "",
    src = "",
    size = 40,
    network = "",
    online = false,
    ring = "" as "" | "new" | "seen" | "close",
    square = false,
  }: {
    name?: string;
    src?: string;
    size?: number;
    network?: string;
    online?: boolean;
    ring?: "" | "new" | "seen" | "close";
    square?: boolean;
  } = $props();

  let failed = $state(false);
  let url = $derived(failed ? "" : mediaSrc(src));
  $effect(() => {
    src;
    failed = false;
  });
</script>

<div class="avatar" class:ring={!!ring} class:new={ring === "new"} class:seen={ring === "seen"} class:close={ring === "close"} style="--s:{size}px">
  <div class="face" class:square style="background:{url ? 'var(--card-2)' : `linear-gradient(180deg, color-mix(in srgb, ${colorFor(name)} 75%, white), ${colorFor(name)})`}">
    {#if url}
      <img src={url} alt="" loading="lazy" draggable="false" onerror={() => (failed = true)} />
    {:else}
      <span style="font-size:{Math.round(size * 0.4)}px">{initials(name)}</span>
    {/if}
  </div>
  {#if network}
    <span class="badge" style="--b:{Math.max(14, Math.round(size * 0.38))}px"><NetworkGlyph {network} size={Math.max(14, Math.round(size * 0.38))} /></span>
  {/if}
  {#if online}
    <span class="online"></span>
  {/if}
</div>

<style>
  .avatar {
    position: relative;
    width: var(--s);
    height: var(--s);
    flex: none;
  }
  .avatar.ring {
    padding: 3px;
    border-radius: 50%;
  }
  .avatar.ring.new {
    background: conic-gradient(from 210deg, #f9ce34, #ee2a7b, #6228d7, #f9ce34);
  }
  .avatar.ring.close {
    background: #1fbf4d;
  }
  .avatar.ring.seen {
    background: var(--text-3);
  }
  .face {
    width: 100%;
    height: 100%;
    border-radius: 50%;
    overflow: hidden;
    display: flex;
    align-items: center;
    justify-content: center;
    color: #fff;
    font-weight: 600;
    letter-spacing: 0.02em;
    user-select: none;
  }
  .avatar.ring .face {
    box-shadow: 0 0 0 2px var(--window);
  }
  .face.square {
    border-radius: 28%;
  }
  img {
    width: 100%;
    height: 100%;
    object-fit: cover;
  }
  .badge {
    position: absolute;
    right: -3px;
    bottom: -3px;
    width: var(--b);
    height: var(--b);
    border-radius: 50%;
    box-shadow: 0 0 0 2px var(--badge-ring, var(--window));
    display: flex;
  }
  .online {
    position: absolute;
    right: 0;
    top: 0;
    width: 28%;
    height: 28%;
    border-radius: 50%;
    background: var(--green);
    box-shadow: 0 0 0 2px var(--badge-ring, var(--window));
  }
</style>
