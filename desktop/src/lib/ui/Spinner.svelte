<script lang="ts">
  import { t } from "../i18n";
  let { size = 18 }: { size?: number } = $props();
</script>

<span class="spin" style="width:{size}px;height:{size}px" aria-label={t("Loading…")}>
  {#each Array(8) as _, i}
    <i style="transform: rotate({i * 45}deg); animation-delay: {-0.8 + i * 0.1}s"></i>
  {/each}
</span>

<style>
  .spin {
    position: relative;
    display: inline-block;
  }
  i {
    position: absolute;
    left: 45%;
    top: 0;
    width: 10%;
    height: 28%;
    border-radius: 2px;
    background: var(--text-2);
    transform-origin: 50% 178%;
    animation: fade 0.8s linear infinite;
  }
  @keyframes fade {
    from {
      opacity: 1;
    }
    to {
      opacity: 0.15;
    }
  }
</style>
