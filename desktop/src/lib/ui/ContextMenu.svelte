<script lang="ts">
  import { closeMenu, menu } from "./menu.svelte";
  import Check from "phosphor-svelte/lib/Check";

  let el = $state<HTMLDivElement>();
  let pos = $state({ x: 0, y: 0 });

  $effect(() => {
    if (!menu.open || !el) return;
    // offset sizes: the opening animation scales the menu, so its drawn box is smaller.
    const w = el.offsetWidth;
    const h = el.offsetHeight;
    const below = menu.y + h <= window.innerHeight - 8;
    pos = {
      x: Math.max(8, Math.min(menu.x, window.innerWidth - w - 8)),
      // Opens upwards when there is no room under the pointer.
      y: below ? menu.y : Math.max(8, Math.min(menu.y - h, window.innerHeight - h - 8)),
    };
  });
</script>

<svelte:window
  onmousedown={(e) => {
    if (menu.open && el && !el.contains(e.target as Node)) closeMenu();
  }}
  onkeydown={(e) => e.key === "Escape" && closeMenu()}
  onblur={closeMenu}
/>

{#if menu.open}
  <div class="menu glass" bind:this={el} style="left:{pos.x || menu.x}px;top:{pos.y || menu.y}px;min-width:{Math.max(200, menu.minWidth)}px" role="menu">
    {#each menu.items as item}
      {#if item.separator}
        <div class="sep"></div>
      {:else if item.emojis}
        <div class="emojis">
          {#each item.emojis.list as e}
            <button
              onclick={() => {
                closeMenu();
                item.emojis!.pick(e);
              }}>{e}</button
            >
          {/each}
        </div>
      {:else}
        <button
          class="item"
          class:danger={item.danger}
          disabled={item.disabled}
          role="menuitem"
          onclick={() => {
            closeMenu();
            item.action?.();
          }}
        >
          {#if item.checked !== undefined}<span class="tick">{#if item.checked}<Check size={13} weight="bold" />{/if}</span>{/if}
          {#if item.icon}<item.icon size={15} />{/if}
          <span>{item.label}</span>
        </button>
      {/if}
    {/each}
  </div>
{/if}

<style>
  .menu {
    position: fixed;
    z-index: 100;
    min-width: 200px;
    padding: 5px;
    border-radius: 12px;
    background: var(--card);
    box-shadow: var(--shadow);
    max-height: calc(100vh - 16px);
    overflow-y: auto;
    animation: pop-in 0.2s var(--ease-out);
    transform-origin: top left;
  }
  .item {
    display: flex;
    align-items: center;
    gap: 9px;
    width: 100%;
    padding: 5px 9px;
    border-radius: 6px;
    text-align: left;
    font-size: 13px;
  }
  .item:hover:not(:disabled) {
    background: var(--blue);
    color: #fff;
  }
  .tick {
    width: 13px;
    display: inline-flex;
    flex: none;
  }
  .item.danger {
    color: var(--red);
  }
  .item.danger:hover {
    background: var(--red);
    color: #fff;
  }
  .item:disabled {
    opacity: 0.4;
  }
  .sep {
    height: 0.5px;
    background: var(--separator);
    margin: 4px 8px;
  }
  .emojis {
    display: flex;
    justify-content: space-between;
    padding: 2px 2px 4px;
  }
  .emojis button {
    font-size: 21px;
    width: 34px;
    height: 34px;
    border-radius: 50%;
    transition: transform 0.12s, background 0.12s;
  }
  .emojis button:hover {
    background: var(--hover);
    transform: scale(1.2);
  }
</style>
