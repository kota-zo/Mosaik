<script lang="ts" module>
  import type { Message } from "../../engine/models";
  import { errText } from "../../util/said";

  /** The marks of a received Snap or view-once photo that can be opened here. */
  const WATCHABLE = new Set(["replayed", "viewed"]);

  /** A Snap kept in the chat (saved by someone, or sent to be kept): an ordinary photo or video. */
  export function snapKept(m: Message): boolean {
    const s = m.content?.["com.omnichat.snap"];
    return !!s && !!(m.content?.url || m.content?.file?.url) && (!!s.saved || s.save_policy === 2);
  }

  /** The message's view-once state: "replayed"/"viewed" (can be opened), "opened", "phone_only", "sent"; "" for none. */
  export function viewOnceOf(m: Message): string {
    if (snapKept(m)) return "";
    const v = m.content?.["com.omnichat.view_once"];
    return typeof v === "string" ? v : v === true ? "sent" : "";
  }

  /** Incoming Snaps not opened yet that can be watched here, oldest first (Snapchat's order). */
  export function unopenedSnaps(messages: Message[]): Message[] {
    return messages
      .filter((m) => !m.mine && !m.redacted && !!m.content?.["com.omnichat.snap"] && WATCHABLE.has(viewOnceOf(m)) && !m.content["com.omnichat.snap"].opened)
      .sort((a, b) => a.ts - b.ts);
  }

  export const canOpen = (m: Message) => WATCHABLE.has(viewOnceOf(m));
</script>

<script lang="ts">
  // Snaps (and other networks' view-once photos), as Snapchat shows them: full screen, a click for
  // the next one, held to pause, Escape to close. Each is opened through the engine, which counts
  // the view (or not, in ghost mode) and deletes the file after its last opening.
  import { onDestroy } from "svelte";
  import { api, mediaUrlOf } from "../../engine/models";
  import { mediaSrc } from "../../engine/networks";
  import { parse } from "../../engine/transport";
  import { shortTime, t } from "../../i18n";
  import Avatar from "../../ui/Avatar.svelte";
  import Spinner from "../../ui/Spinner.svelte";
  import X from "phosphor-svelte/lib/X";
  import BookmarkSimple from "phosphor-svelte/lib/BookmarkSimple";
  import ChatCircle from "phosphor-svelte/lib/ChatCircle";
  import Pause from "phosphor-svelte/lib/Pause";

  let {
    roomId,
    name,
    avatar = "",
    snaps,
    onclose,
    onchat,
  }: { roomId: string; name: string; avatar?: string; snaps: Message[]; onclose: () => void; onchat?: () => void } = $props();

  let index = $state(0);
  let path = $state("");
  let isVideo = $state(false);
  let error = $state("");
  let loading = $state(true);
  let held = $state(false);
  let saved = $state<Record<string, boolean>>({});
  let opened: string | null = null;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let left = 0;
  let startedAt = 0;
  let video = $state<HTMLVideoElement>();

  let current = $derived(snaps[index]);
  let meta = $derived(current?.content?.["com.omnichat.snap"] ?? null);
  let isSnap = $derived(!!meta);
  let savedNow = $derived(current ? (saved[current.id] ?? !!meta?.saved_me) : false);

  function closeOpened() {
    if (opened) api.viewOnceClosed(roomId, opened).catch(() => {});
    opened = null;
  }

  async function show(i: number) {
    clearTimer();
    closeOpened();
    const m = snaps[i];
    if (!m) return onclose();
    loading = true;
    error = "";
    path = "";
    try {
      const r = parse<{ path: string; remaining: number }>(await api.viewOnceOpen(roomId, m.id), { path: "", remaining: 0 });
      if (i !== index) return;
      opened = m.id;
      path = r.path;
      isVideo = m.content?.msgtype === "m.video" || /\.(mp4|mov|webm)$/i.test(r.path);
      loading = false;
      prefetch(i);
      if (!isVideo) {
        // A photo stays its time (Snapchat's timer), or until a click when it has none.
        const ms = Number(m.content?.["com.omnichat.snap"]?.duration_ms) || 0;
        if (ms > 0) arm(ms);
      }
    } catch (e) {
      loading = false;
      error = String(e).includes("already opened") ? t("Opened") : errText(e);
    }
  }

  // The next two Snaps come down while this one shows, one after the other (never next to the one
  // on screen, which would share its bandwidth), and their pictures are decoded: opening them
  // then finds the file there. Downloading isn't opening: no view is counted.
  const ahead = new Set<string>();
  async function prefetch(from: number) {
    for (const m of snaps.slice(from + 1, from + 3)) {
      if (ahead.has(m.id)) continue;
      ahead.add(m.id);
      const uri = mediaUrlOf(m);
      if (!uri) continue;
      try {
        const p = await api.mediaPath(uri);
        if (p && m.content?.msgtype !== "m.video" && !/\.(mp4|mov|webm)$/i.test(p)) {
          const img = new Image();
          img.src = mediaSrc("file:" + p);
          await img.decode().catch(() => {});
        }
      } catch {
        ahead.delete(m.id);
      }
    }
  }

  function arm(ms: number) {
    left = ms;
    startedAt = Date.now();
    timer = setTimeout(next, ms);
  }
  function clearTimer() {
    if (timer) clearTimeout(timer);
    timer = null;
  }

  function next() {
    if (index + 1 < snaps.length) {
      index += 1;
      show(index);
    } else close();
  }

  function close() {
    clearTimer();
    closeOpened();
    onclose();
  }

  // Held: paused (the photo's timer, the video).
  let holdTimer: ReturnType<typeof setTimeout> | null = null;
  let wasHeld = false;
  function down() {
    wasHeld = false;
    holdTimer = setTimeout(() => {
      wasHeld = true;
      held = true;
      if (timer) {
        clearTimer();
        left -= Date.now() - startedAt;
      }
      video?.pause();
    }, 220);
  }
  function up() {
    if (holdTimer) clearTimeout(holdTimer);
    if (held) {
      held = false;
      if (left > 0 && !isVideo && path) arm(left);
      video?.play().catch(() => {});
    }
  }
  function click() {
    if (wasHeld) return;
    next();
  }

  async function toggleSave(e: MouseEvent) {
    e.stopPropagation();
    if (!current) return;
    const on = !savedNow;
    saved[current.id] = on;
    await api.snapSaveMessage(roomId, current.id, on).catch((err) => {
      saved[current.id] = !on;
      error = errText(err);
    });
  }

  function keys(e: KeyboardEvent) {
    if (e.key === "Escape") close();
    else if (e.key === " " || e.key === "ArrowRight") {
      e.preventDefault();
      next();
    }
  }

  show(0);
  onDestroy(() => {
    clearTimer();
    closeOpened();
  });
</script>

<svelte:window onkeydown={keys} />

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
<div class="player" onclick={click} onmousedown={down} onmouseup={up} onmouseleave={up}>
  <div class="frame">
    {#if loading}
      <Spinner size={28} />
    {:else if error}
      <p class="err">{error}</p>
    {:else if path}
      {#if isVideo}
        <!-- svelte-ignore a11y_media_has_caption -->
        <video bind:this={video} src={mediaSrc("file:" + path)} autoplay playsinline onended={next}></video>
      {:else}
        <img src={mediaSrc("file:" + path)} alt="" draggable="false" />
      {/if}
    {/if}

    <div class="top">
      <Avatar {name} src={avatar} size={34} />
      <div class="who">
        <b class="ellipsis">{name}</b>
        {#if current}<span>{shortTime(current.ts)}{snaps.length > 1 ? ` · ${index + 1}/${snaps.length}` : ""}</span>{/if}
      </div>
      <span class="sp"></span>
      {#if isSnap}
        <button class="round" class:on={savedNow} title={savedNow ? t("Unsave in chat") : t("Save in chat")} aria-label={t("Save in chat")} onclick={toggleSave}>
          <BookmarkSimple size={18} weight={savedNow ? "fill" : "regular"} />
        </button>
      {/if}
      <button class="round" aria-label={t("Close")} onclick={(e) => (e.stopPropagation(), close())}><X size={18} /></button>
    </div>

    {#if held}<div class="paused"><Pause size={34} weight="fill" /></div>{/if}

    {#if onchat}
      <button class="chat" onclick={(e) => (e.stopPropagation(), close(), onchat?.())}>
        <ChatCircle size={17} /> {t("Chat")}
      </button>
    {/if}
  </div>
</div>

<style>
  .player {
    border-radius: var(--r-frame, 0);
    overflow: hidden;
    position: fixed;
    inset: 0;
    z-index: 80;
    background: rgba(0, 0, 0, 0.94);
    display: flex;
    align-items: center;
    justify-content: center;
    animation: fade-in 0.15s ease-out;
    user-select: none;
  }
  .frame {
    position: relative;
    height: min(92vh, 900px);
    aspect-ratio: 9 / 16;
    max-width: 96vw;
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
  .top {
    position: absolute;
    top: 0;
    left: 0;
    right: 0;
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 14px;
    background: linear-gradient(to bottom, rgba(0, 0, 0, 0.55), transparent);
  }
  .who {
    display: flex;
    flex-direction: column;
    min-width: 0;
    font-size: 13px;
    text-shadow: 0 1px 2px rgba(0, 0, 0, 0.5);
  }
  .who span {
    font-size: 11.5px;
    opacity: 0.8;
  }
  .sp {
    flex: 1;
  }
  .round {
    width: 36px;
    height: 36px;
    border-radius: 50%;
    display: flex;
    align-items: center;
    justify-content: center;
    background: rgba(255, 255, 255, 0.16);
    color: #fff;
    backdrop-filter: blur(12px);
  }
  .round:hover {
    background: rgba(255, 255, 255, 0.28);
  }
  .round.on {
    color: #fffc00;
  }
  .paused {
    position: absolute;
    inset: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    pointer-events: none;
    opacity: 0.8;
  }
  .chat {
    position: absolute;
    bottom: 16px;
    left: 50%;
    transform: translateX(-50%);
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 9px 18px;
    border-radius: 999px;
    background: rgba(255, 255, 255, 0.18);
    color: #fff;
    font-weight: 600;
    backdrop-filter: blur(12px);
  }
  .err {
    padding: 24px;
    text-align: center;
    opacity: 0.85;
  }
</style>
