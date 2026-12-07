<script lang="ts" generics="T extends string | number">
  // A list drawn like the rest of Mosaik: a field that opens the app's own menu under it, the
  // choice ticked (the webview's <select> opens the system's menu, unlike everything else).
  import CaretUpDown from "phosphor-svelte/lib/CaretUpDown";
  import { closeMenu, menu, openMenuUnder } from "./menu.svelte";

  let {
    value = $bindable(),
    options,
    onchange,
    class: klass = "",
    disabled = false,
    label = "",
  }: {
    value: T;
    options: { value: T; label: string }[];
    onchange?: (v: T) => void;
    class?: string;
    disabled?: boolean;
    /** What the list is about, for screen readers. */
    label?: string;
  } = $props();

  const id = "select-" + Math.random().toString(36).slice(2);
  let btn = $state<HTMLButtonElement>();
  // Pressed while its menu is open: that press closes it, the click mustn't open it again.
  let closing = false;
  let shown = $derived(options.find((o) => o.value === value)?.label ?? "");
  let open = $derived(menu.open && menu.owner === id);

  function toggle() {
    if (closing || !btn) return void (closing = false);
    openMenuUnder(
      btn,
      options.map((o) => ({
        label: o.label,
        checked: o.value === value,
        action: () => {
          value = o.value;
          onchange?.(o.value);
        },
      })),
      id,
    );
  }
</script>

<button
  bind:this={btn}
  type="button"
  class="field select {klass}"
  class:open
  {disabled}
  aria-label={label || undefined}
  aria-haspopup="menu"
  aria-expanded={open}
  onmousedown={() => (closing = open)}
  onclick={toggle}
  onkeydown={(e) => {
    if (e.key === "Escape" && open) closeMenu();
  }}
>
  <span class="value">{shown}</span>
  <CaretUpDown size={12} weight="bold" />
</button>

<style>
  .select {
    width: auto;
    max-width: 100%;
    flex: none;
    display: inline-flex;
    align-items: center;
    gap: 8px;
    text-align: left;
    color: var(--text);
    transition: background 0.15s;
  }
  .select:hover:not(:disabled),
  .select.open {
    background: var(--fill-strong);
  }
  .select.wide {
    width: 100%;
    flex: 1;
  }
  .select:disabled {
    opacity: 0.5;
  }
  .value {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .select :global(svg) {
    flex: none;
    color: var(--text-3);
  }
</style>
