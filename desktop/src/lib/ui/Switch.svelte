<script lang="ts">
  import { t } from "../i18n";
  let { checked = $bindable(false), onchange }: { checked?: boolean; onchange?: (v: boolean) => void } = $props();
</script>

<button
  class="switch"
  class:on={checked}
  role="switch"
  aria-checked={checked}
  aria-label={checked ? t("On") : t("Off")}
  onclick={() => {
    checked = !checked;
    onchange?.(checked);
  }}
>
  <span class="thumb"></span>
</button>

<style>
  .switch {
    width: 38px;
    height: 22px;
    border-radius: 999px;
    background: var(--fill-strong);
    position: relative;
    flex: none;
    transition: background 0.18s;
  }
  .switch.on {
    background: var(--green);
  }
  .thumb {
    position: absolute;
    top: 2px;
    left: 2px;
    width: 18px;
    height: 18px;
    border-radius: 50%;
    background: #fff;
    box-shadow: 0 2px 4px rgba(0, 0, 0, 0.22);
    transition: transform 0.22s cubic-bezier(0.3, 1.4, 0.5, 1);
  }
  .on .thumb {
    transform: translateX(16px);
  }
</style>
