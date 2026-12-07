<script lang="ts">
  // A network's badge as the Android app draws it (ui/Common.kt): its glyph on its colour in a
  // rounded square; Instagram on its gradient, Snapchat's white ghost with its black outline on
  // yellow, TikTok's white note with its cyan and red edges on black.
  import { GHOST, LOGOS } from "../engine/logos";
  import { networkColor } from "../engine/networks";

  let { network, size = 16, plain = false }: { network: string; size?: number; plain?: boolean } = $props();

  const BACK: Record<string, string> = {
    tiktok: "#010101",
    instagram: "linear-gradient(45deg, #FEDA75, #FA7E1E, #D62976, #962FBF, #4F5BD5)",
  };
  let back = $derived(BACK[network] ?? networkColor(network));
  // The ghost's thin outline, as Snapchat's own logo, at least a pixel on small badges.
  let outline = $derived(Math.max(14, 512 / (size * 0.94)));
</script>

{#if plain}
  <svg width={size} height={size} viewBox="0 0 24 24" fill="currentColor" aria-label={network}><path d={LOGOS[network] ?? ""} /></svg>
{:else}
  <span class="glyph" style="width:{size}px;height:{size}px;background:{back}" aria-label={network}>
    {#if network === "snapchat"}
      <svg width={size * 0.94} height={size * 0.94} viewBox="0 0 512 512">
        <path d={GHOST} fill="#fff" stroke="#000" stroke-width={outline} stroke-linejoin="round" paint-order="fill" />
      </svg>
    {:else if network === "tiktok"}
      <svg width={size * 0.62} height={size * 0.62} viewBox="-1 -1 26 26">
        <path d={LOGOS.tiktok} fill="#25F4EE" transform="translate(-1.1 -1.1)" />
        <path d={LOGOS.tiktok} fill="#FE2C55" transform="translate(1.1 1.1)" />
        <path d={LOGOS.tiktok} fill="#fff" />
      </svg>
    {:else if LOGOS[network]}
      <svg width={size * 0.62} height={size * 0.62} viewBox="0 0 24 24" fill="#fff"><path d={LOGOS[network]} /></svg>
    {/if}
  </span>
{/if}

<style>
  .glyph {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    /* A rounded square, never mistaken for the round "online" dot. */
    border-radius: 30%;
    flex: none;
    overflow: hidden;
  }
</style>
