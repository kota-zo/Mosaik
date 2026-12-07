<script lang="ts" module>
  import type { Message } from "../../engine/models";
  import { errText } from "../../util/said";

  /** The video ID of a TikTok video link (tiktok.com/@user/video/<id>). */
  export function tiktokVideoOf(url: string): string {
    return /^https?:\/\/(www\.|m\.)?tiktok\.com\/@[^/]*\/video\/(\d+)/.exec(url)?.[2] ?? "";
  }

  /** A TikTok video shared in a chat: its ID and the preview TikTok sent with it. */
  export function tiktokShare(m: Message): { id: string; p: any; link: string } | null {
    const body: string = m.content?.body ?? "";
    const link = body.split("\n").map((l) => l.trim()).find((l) => tiktokVideoOf(l));
    if (!link) return null;
    return { id: tiktokVideoOf(link), p: m.content?.["com.beeper.linkpreviews"]?.[0] ?? {}, link };
  }

  /** The link previews a message carries (title, text, picture of the pages it links to). */
  export const previewsOf = (m: Message): any[] => (m.content?.["com.beeper.linkpreviews"] ?? []).filter((p: any) => p && (p["og:title"] || p["og:description"] || p["og:image"]));
</script>

<script lang="ts">
  // A message's link previews, and TikTok videos shared in a chat (the cover in its proportions,
  // played here from TikTok's embed player), as on the phone (InstagramMore.kt).
  import { api } from "../../engine/models";
  import { mediaSrc, remoteVideoSrc } from "../../engine/networks";
  import { parse } from "../../engine/transport";
  import { webHref } from "../../util/links";
  import { t } from "../../i18n";
  import Play from "phosphor-svelte/lib/Play";
  import X from "phosphor-svelte/lib/X";

  let { msg }: { msg: Message } = $props();

  let share = $derived(tiktokShare(msg));
  let previews = $derived(share ? [] : previewsOf(msg));
  let playing = $state<any>(null);
  let error = $state("");

  async function play() {
    if (!share) return;
    error = "";
    playing = { loading: true };
    const v = parse<any>(await api.tiktokVideo(share.id).catch((e) => ((error = errText(e)), "")), null);
    playing = v ?? null;
    if (!v && !error) error = t("This video can't be played here");
  }

  let ratio = $derived.by(() => {
    const p = share?.p ?? {};
    const w = Number(p["og:image:width"]) || 0;
    const h = Number(p["og:image:height"]) || 0;
    return Math.min(1.91, Math.max(0.5, w && h ? w / h : 9 / 16));
  });
</script>

{#if share}
  <button class="tt" onclick={play}>
    <div class="cover" style:aspect-ratio={ratio}>
      {#if share.p["og:image"]}<img src={mediaSrc(share.p["og:image"])} alt="" loading="lazy" />{/if}
      <span class="playmark"><Play size={26} weight="fill" /></span>
      {#if (share.p["og:description"] ?? "").startsWith("@")}<span class="author">{share.p["og:description"]}</span>{/if}
    </div>
    {#if share.p["og:title"]}<span class="ttitle">{share.p["og:title"]}</span>{/if}
  </button>
  {#if error}<span class="err">{error} · <a href={webHref(share.link)} target="_blank" rel="noreferrer">TikTok ↗</a></span>{/if}
{:else}
  {#each previews as p, i (i)}
    <a class="lp" href={webHref(p["matched_url"] || p["og:url"])} target="_blank" rel="noreferrer">
      {#if p["og:image"]}<img src={mediaSrc(p["og:image"])} alt="" loading="lazy" />{/if}
      <span class="lp-t">
        {#if p["og:site_name"]}<small>{p["og:site_name"]}</small>{/if}
        {#if p["og:title"]}<b>{p["og:title"]}</b>{/if}
        {#if p["og:description"]}<span class="lp-d">{p["og:description"]}</span>{/if}
      </span>
    </a>
  {/each}
{/if}

{#if playing}
  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
  <div class="player" onclick={() => (playing = null)}>
    <div class="frame" onclick={(e) => e.stopPropagation()}>
      {#if playing.loading}
        <span class="dim">…</span>
      {:else}
        <!-- svelte-ignore a11y_media_has_caption -->
        <video src={remoteVideoSrc(playing.url)} poster={playing.cover ? mediaSrc(playing.cover) : undefined} autoplay controls loop playsinline></video>
        <div class="info">
          <b>@{playing.username}</b>
          {#if playing.desc}<span>{playing.desc}</span>{/if}
          <a href={webHref(share?.link)} target="_blank" rel="noreferrer">{t("Open in TikTok")} ↗</a>
        </div>
      {/if}
      <button class="close" aria-label={t("Close")} onclick={() => (playing = null)}><X size={18} /></button>
    </div>
  </div>
{/if}

<style>
  .tt {
    display: flex;
    flex-direction: column;
    width: 220px;
    margin: 4px;
    border-radius: 16px;
    overflow: hidden;
    background: color-mix(in srgb, currentColor 8%, transparent);
    text-align: left;
  }
  .cover {
    position: relative;
    width: 100%;
    background: linear-gradient(#3a3a3a, #161616);
    display: flex;
    align-items: center;
    justify-content: center;
  }
  .cover img {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    object-fit: cover;
  }
  .playmark {
    position: relative;
    width: 54px;
    height: 54px;
    border-radius: 50%;
    background: rgba(0, 0, 0, 0.45);
    color: #fff;
    display: flex;
    align-items: center;
    justify-content: center;
  }
  .author {
    position: absolute;
    left: 0;
    right: 0;
    bottom: 0;
    padding: 18px 10px 8px;
    color: #fff;
    font-weight: 600;
    font-size: 12.5px;
    background: linear-gradient(transparent, rgba(0, 0, 0, 0.6));
  }
  .ttitle {
    padding: 8px 12px 10px;
    font-size: 13px;
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
  }
  .err {
    font-size: 12px;
    padding: 0 10px 6px;
    opacity: 0.8;
  }
  .lp {
    display: flex;
    gap: 10px;
    margin: 0 6px 6px;
    padding: 8px;
    border-radius: 10px;
    background: color-mix(in srgb, currentColor 8%, transparent);
    color: inherit;
    text-decoration: none;
    max-width: 380px;
  }
  .lp img {
    width: 64px;
    height: 64px;
    object-fit: cover;
    border-radius: 8px;
    flex: none;
  }
  .lp-t {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
    font-size: 12.5px;
  }
  .lp-t small {
    opacity: 0.7;
  }
  .lp-d {
    opacity: 0.8;
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
  }
  .player {
    position: fixed;
    inset: 0;
    z-index: 80;
    background: rgba(0, 0, 0, 0.92);
    display: flex;
    align-items: center;
    justify-content: center;
  }
  .frame {
    position: relative;
    height: min(90vh, 880px);
    aspect-ratio: 9 / 16;
    max-width: 94vw;
    border-radius: 18px;
    overflow: hidden;
    background: #000;
    display: flex;
    align-items: center;
    justify-content: center;
    color: #fff;
  }
  .frame video {
    width: 100%;
    height: 100%;
    object-fit: contain;
  }
  .info {
    position: absolute;
    left: 0;
    right: 0;
    bottom: 48px;
    padding: 14px;
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: 13px;
    background: linear-gradient(transparent, rgba(0, 0, 0, 0.7));
    pointer-events: none;
  }
  .info a {
    color: #fff;
    pointer-events: auto;
  }
  .close {
    position: absolute;
    top: 12px;
    right: 12px;
    width: 36px;
    height: 36px;
    border-radius: 50%;
    background: rgba(255, 255, 255, 0.18);
    color: #fff;
    display: flex;
    align-items: center;
    justify-content: center;
  }
</style>
