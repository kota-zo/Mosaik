<script lang="ts" module>
  export interface StoryItem {
    id: string;
    ts: number;
    url: string;
    thumb?: string;
    video: boolean;
    text?: string;
    bg?: string;
    seen: boolean;
    liked?: boolean;
    raw?: any;
  }
  export interface StoryPerson {
    key: string;
    name: string;
    avatar: string;
    network: string;
    load: () => Promise<StoryItem[]>;
    seen: (item: StoryItem) => void;
    like?: (item: StoryItem, on: boolean) => Promise<unknown>;
    reply?: (item: StoryItem, text: string) => Promise<unknown>;
    /** Votes on a poll sticker; answers the new counts ([] when the network doesn't say). */
    vote?: (item: StoryItem, pollId: string, index: number) => Promise<number[]>;
    /** The account the stories were read with, shown when there are several. */
    account?: string;
  }

</script>

<script lang="ts">
  // Full-window stories, one person after another, as on a phone: tap the right half (or →)
  // for the next, the left half (←) for the previous.
  import { untrack } from "svelte";
  import { mediaSrc } from "../engine/networks";
  import { shortTime, t } from "../i18n";
  import Avatar from "../ui/Avatar.svelte";
  import Spinner from "../ui/Spinner.svelte";
  import X from "phosphor-svelte/lib/X";
  import Heart from "phosphor-svelte/lib/Heart";
  import PaperPlaneTilt from "phosphor-svelte/lib/PaperPlaneTilt";
  import MusicNotes from "phosphor-svelte/lib/MusicNotes";
  import LinkSimple from "phosphor-svelte/lib/LinkSimple";
  import { openUrl } from "@tauri-apps/plugin-opener";
  import { inTauri } from "../engine/transport";
  import { app } from "../state/app.svelte";

  let { people, start = 0, onclose }: { people: StoryPerson[]; start?: number; onclose: () => void } = $props();

  let pi = $state(untrack(() => start));
  let ii = $state(0);
  let items = $state<StoryItem[]>([]);
  let loading = $state(true);
  let progress = $state(0);
  let paused = $state(false);
  let replyText = $state("");
  let video = $state<HTMLVideoElement>();
  const IMAGE_MS = 5500;

  let person = $derived(people[pi]);
  let item = $derived(items[ii]);

  $effect(() => {
    const p = person;
    if (!p) return;
    loading = true;
    items = [];
    p.load().then((list) => {
      if (people[pi] !== p) return;
      items = list;
      // Start at the first one not seen yet.
      const first = list.findIndex((x) => !x.seen);
      ii = first >= 0 ? first : 0;
      loading = false;
    });
  });

  $effect(() => {
    const it = item;
    if (!it) return;
    progress = 0;
    person.seen(it);
    if (it.video) return;
    let last = performance.now();
    let raf = 0;
    const step = (now: number) => {
      if (!paused) progress += (now - last) / IMAGE_MS;
      last = now;
      if (progress >= 1) next();
      else raf = requestAnimationFrame(step);
    };
    raf = requestAnimationFrame(step);
    return () => cancelAnimationFrame(raf);
  });

  function next() {
    if (ii < items.length - 1) ii++;
    else if (pi < people.length - 1) {
      pi++;
      ii = 0;
    } else onclose();
  }
  function prev() {
    if (ii > 0) ii--;
    else if (pi > 0) {
      pi--;
      ii = 0;
    }
  }

  function key(e: KeyboardEvent) {
    if ((e.target as HTMLElement)?.tagName === "INPUT") return;
    if (e.key === "Escape") onclose();
    else if (e.key === "ArrowRight") next();
    else if (e.key === "ArrowLeft") prev();
    else if (e.key === " ") paused = !paused;
  }

  /** A link, a mention or a shared post in the story: opened in the browser. */
  function openLink(url: string) {
    paused = true;
    if (inTauri) openUrl(url).catch(() => {});
    else window.open(url, "_blank");
  }

  async function vote(pollId: string, index: number) {
    const it = item;
    if (!it || !person.vote) return;
    const poll = (it.raw?.polls ?? []).find((p: any) => p.id === pollId);
    if (!poll || poll.vote != null) return;
    const counts = await app.run(() => person.vote!(it, pollId, index));
    if (!counts) return;
    poll.vote = index;
    poll.options = poll.options.map((o: any, i: number) => ({ ...o, count: counts[i] ?? o.count + (i === index ? 1 : 0) }));
    it.raw = { ...it.raw };
  }

  async function sendReply(e: Event) {
    e.preventDefault();
    if (!replyText.trim() || !person.reply || !item) return;
    await person.reply(item, replyText.trim());
    replyText = "";
  }
</script>

<svelte:window onkeydown={key} />

<div class="viewer">
  <div class="stage">
    <div class="bars">
      {#each items as it, i (it.id)}
        <span class="bar"><i style="width:{i < ii ? 100 : i === ii ? progress * 100 : 0}%"></i></span>
      {/each}
    </div>
    <div class="who">
      <Avatar name={person?.name ?? ""} src={person?.avatar} size={32} network={person?.network} />
      <b>{person?.name}</b>
      {#if person?.account}<span class="time">· {person.account}</span>{/if}
      {#if item}<span class="time">{shortTime(item.ts)}</span>{/if}
      <span class="sp"></span>
      <button class="x" aria-label={t("Close")} onclick={onclose}><X size={20} /></button>
    </div>

    {#if loading}
      <div class="center"><Spinner size={28} /></div>
    {:else if item}
      {#if item.text && !item.url}
        <div class="text-story" style="background:{/^#[0-9a-f]{3,8}$/i.test(item.bg ?? "") ? item.bg : "#5856d6"}">{item.text}</div>
      {:else if item.video}
        <!-- svelte-ignore a11y_media_has_caption -->
        <video
          bind:this={video}
          src={mediaSrc(item.url)}
          poster={item.thumb ? mediaSrc(item.thumb) : undefined}
          autoplay
          playsinline
          ontimeupdate={(e) => {
            const v = e.currentTarget as HTMLVideoElement;
            progress = v.duration ? v.currentTime / v.duration : 0;
          }}
          onended={next}
        ></video>
      {:else}
        <img src={mediaSrc(item.url)} alt="" />
      {/if}
      {#if item.text && item.url}<div class="caption">{item.text}</div>{/if}
      {#if item.raw?.music?.title}
        <div class="music"><MusicNotes size={13} weight="fill" /> <span class="ellipsis">{item.raw.music.title}{item.raw.music.artist ? " · " + item.raw.music.artist : ""}</span></div>
      {/if}
      {#each item.raw?.links ?? [] as l (l.url)}
        <button
          class="sticker-link"
          style="left:{(l.x ?? 0.5) * 100}%;top:{(l.y ?? 0.5) * 100}%"
          title={l.url}
          onclick={(e) => {
            e.stopPropagation();
            openLink(l.url);
          }}
        >
          {#if l.kind === "link"}<LinkSimple size={13} />{/if}
          <span class="ellipsis">{l.label}</span>
        </button>
      {/each}
      {#each item.raw?.polls ?? [] as p (p.id)}
        {@const total = p.options.reduce((a: number, o: any) => a + (o.count ?? 0), 0)}
        <div class="poll" style="left:{p.x * 100}%;top:{p.y * 100}%;transform:translate(-50%,-50%) rotate({p.r ?? 0}deg)">
          {#if p.question}<div class="pq">{p.question}</div>{/if}
          <div class="popts">
            {#each p.options as o, i (i)}
              {@const shown = p.vote != null || !p.can_vote}
              <button
                class="popt"
                class:mine={p.vote === i}
                disabled={!p.can_vote || p.vote != null || !person.vote}
                onclick={(e) => {
                  e.stopPropagation();
                  vote(p.id, i);
                }}
              >
                {#if shown && total > 0}<i style="width:{Math.round(((o.count ?? 0) * 100) / total)}%"></i>{/if}
                <span>{o.text}</span>
                {#if shown && total > 0}<b>{Math.round(((o.count ?? 0) * 100) / total)}%</b>{/if}
              </button>
            {/each}
          </div>
        </div>
      {/each}
    {:else}
      <div class="center dim">{t("Nothing here yet")}</div>
    {/if}

    <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
    <div class="tap left" onclick={prev}></div>
    <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
    <div class="tap right" onclick={next}></div>

    {#if item && (person.reply || person.like)}
      <form class="reply" onsubmit={sendReply}>
        {#if person.reply}
          <input placeholder={t("Reply to the story…")} bind:value={replyText} onfocus={() => (paused = true)} onblur={() => (paused = false)} />
          <button type="submit" aria-label={t("Send")}><PaperPlaneTilt size={20} /></button>
        {/if}
        {#if person.like}
          <button
            type="button"
            aria-label={t("Like")}
            onclick={async () => {
              const on = !item.liked;
              await person.like!(item, on);
              item.liked = on;
            }}><Heart size={22} weight={item.liked ? "fill" : "regular"} color={item.liked ? "#ff3040" : "#fff"} /></button
          >
        {/if}
      </form>
    {/if}
  </div>
</div>

<style>
  .viewer {
    border-radius: var(--r-frame, 0);
    overflow: hidden;
    position: fixed;
    inset: 0;
    z-index: 80;
    background: #0b0b0d;
    display: flex;
    align-items: center;
    justify-content: center;
    animation: fade-in 0.15s;
  }
  .stage {
    position: relative;
    height: calc(100vh - 32px);
    aspect-ratio: 9 / 16;
    max-width: calc(100vw - 32px);
    border-radius: 18px;
    overflow: hidden;
    background: #000;
    display: flex;
    align-items: center;
    justify-content: center;
    color: #fff;
  }
  img,
  video {
    width: 100%;
    height: 100%;
    object-fit: contain;
  }
  .bars {
    position: absolute;
    top: 10px;
    left: 10px;
    right: 10px;
    display: flex;
    gap: 3px;
    z-index: 3;
  }
  .bar {
    flex: 1;
    height: 2.5px;
    border-radius: 2px;
    background: rgba(255, 255, 255, 0.35);
    overflow: hidden;
  }
  .bar i {
    display: block;
    height: 100%;
    background: #fff;
  }
  .who {
    position: absolute;
    top: 20px;
    left: 12px;
    right: 8px;
    display: flex;
    align-items: center;
    gap: 8px;
    z-index: 3;
    --badge-ring: #000;
    text-shadow: 0 1px 3px rgba(0, 0, 0, 0.5);
  }
  .time {
    opacity: 0.75;
    font-size: 12px;
  }
  .sp {
    flex: 1;
  }
  .x {
    color: #fff;
    padding: 6px;
    z-index: 4;
  }
  .tap {
    position: absolute;
    top: 70px;
    bottom: 70px;
    width: 50%;
    z-index: 2;
  }
  .tap.left {
    left: 0;
  }
  .tap.right {
    right: 0;
  }
  .center {
    color: #fff;
  }
  .text-story {
    width: 100%;
    height: 100%;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 30px;
    text-align: center;
    font-size: 24px;
    font-weight: 600;
  }
  .music {
    position: absolute;
    top: 58px;
    left: 14px;
    max-width: 70%;
    display: flex;
    align-items: center;
    gap: 5px;
    padding: 4px 10px;
    border-radius: 99px;
    background: rgba(0, 0, 0, 0.4);
    backdrop-filter: blur(12px);
    color: #fff;
    font-size: 12px;
    z-index: 3;
  }
  .sticker-link {
    position: absolute;
    transform: translate(-50%, -50%);
    z-index: 4;
    max-width: 70%;
    display: flex;
    align-items: center;
    gap: 5px;
    padding: 6px 12px;
    border-radius: 10px;
    background: rgba(255, 255, 255, 0.92);
    color: #1d1d1f;
    font-size: 12.5px;
    font-weight: 600;
    box-shadow: 0 2px 10px rgba(0, 0, 0, 0.25);
    opacity: 0.85;
  }
  .sticker-link:hover {
    opacity: 1;
  }
  .poll {
    position: absolute;
    z-index: 4;
    width: 62%;
    padding: 10px;
    border-radius: 16px;
    background: rgba(255, 255, 255, 0.95);
    color: #1d1d1f;
    box-shadow: 0 6px 24px rgba(0, 0, 0, 0.3);
  }
  .pq {
    font-weight: 700;
    text-align: center;
    margin-bottom: 8px;
    font-size: 14px;
  }
  .popts {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .popt {
    position: relative;
    overflow: hidden;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 9px 12px;
    border-radius: 10px;
    background: #efeff4;
    font-weight: 600;
    font-size: 13px;
    color: #1d1d1f;
  }
  .popt:not(:disabled):hover {
    background: #e2e2ea;
  }
  .popt i {
    position: absolute;
    inset: 0 auto 0 0;
    background: linear-gradient(90deg, #a24bff55, #ff3b8655);
    transition: width 0.4s ease;
  }
  .popt.mine i {
    background: linear-gradient(90deg, #a24bffaa, #ff3b86aa);
  }
  .popt span,
  .popt b {
    position: relative;
  }
  .popt:disabled {
    cursor: default;
  }
  .caption {
    position: absolute;
    bottom: 76px;
    left: 16px;
    right: 16px;
    text-align: center;
    text-shadow: 0 1px 4px rgba(0, 0, 0, 0.7);
  }
  .reply {
    position: absolute;
    bottom: 14px;
    left: 12px;
    right: 12px;
    display: flex;
    align-items: center;
    gap: 8px;
    z-index: 3;
  }
  .reply input {
    flex: 1;
    background: transparent;
    border: 1px solid rgba(255, 255, 255, 0.5);
    border-radius: 999px;
    padding: 9px 14px;
    color: #fff;
    outline: none;
  }
  .reply input::placeholder {
    color: rgba(255, 255, 255, 0.7);
  }
  .reply button {
    color: #fff;
    display: flex;
  }
</style>
