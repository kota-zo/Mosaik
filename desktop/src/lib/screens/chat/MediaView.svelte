<script lang="ts">
  // A message's picture, video, voice note or file, sized from what the network says of it.
  import { canOpen, viewOnceOf } from "./SnapPlayer.svelte";
  import { isSticker, isVoice, mediaUrlOf, msgType, type Message } from "../../engine/models";
  import { mediaSrc } from "../../engine/networks";
  import { shell } from "../../engine/transport";
  import { t } from "../../i18n";
  import { app } from "../../state/app.svelte";
  import { duration, humanSize } from "../../util/preview";
  import Play from "phosphor-svelte/lib/Play";
  import Pause from "phosphor-svelte/lib/Pause";
  import FileText from "phosphor-svelte/lib/FileText";
  import MapPin from "phosphor-svelte/lib/MapPin";
  import Eye from "phosphor-svelte/lib/Eye";
  import Subtitles from "phosphor-svelte/lib/Subtitles";
  import { transcripts } from "../../state/transcripts.svelte";
  import Spinner from "../../ui/Spinner.svelte";

  let { msg, roomId, onopen }: { msg: Message; roomId: string; onopen: (m: Message) => void } = $props();

  let type = $derived(isSticker(msg) ? "sticker" : msgType(msg));
  let info = $derived(msg.content?.info ?? {});
  let url = $derived(mediaUrlOf(msg));
  let thumb = $derived(info.thumbnail_url ?? info.thumbnail_file?.url ?? "");
  let viewOnce = $derived(viewOnceOf(msg));
  let snap = $derived(msg.content?.["com.omnichat.snap"] ?? null);
  // A voice message's text, once asked for (or made before, kept by the engine).
  let voice = $derived(type === "m.audio" && isVoice(msg));
  let transcript = $derived(transcripts.texts[msg.id] ?? "");
  let running = $derived(transcripts.progress[msg.id]);
  let failed = $derived(transcripts.failed[msg.id] ?? "");
  $effect(() => {
    if (voice && msg.id) transcripts.known(msg.id);
  });
  let what = $derived(type === "m.video" ? t("video") : type === "m.audio" ? t("voice message") : t("photo"));

  // Box: at most 340×420 (less in a narrow window, see .pic), keeping the picture's shape; a
  // Snap whose size isn't known is a phone's upright screen, not a landscape box.
  let box = $derived.by(() => {
    const w = Number(info.w) || 0;
    const h = Number(info.h) || 0;
    const maxW = type === "sticker" ? 160 : 340;
    const maxH = type === "sticker" ? 160 : 420;
    if (!w || !h) {
      if (type === "sticker") return { w: 160, h: 160, known: false };
      if (snap) return { w: Math.round((maxH * 9) / 16), h: maxH, known: false };
      return { w: 300, h: 220, known: false };
    }
    const s = Math.min(maxW / w, maxH / h, 1);
    return { w: Math.max(80, Math.round(w * s)), h: Math.max(60, Math.round(h * s)), known: true };
  });

  // Voice notes and audio: a small player.
  let audio = $state<HTMLAudioElement>();
  let playing = $state(false);
  let pos = $state(0);
  let total = $state(0);
  let wave = $derived<number[]>(msg.content?.["org.matrix.msc1767.audio"]?.waveform ?? []);
  let bars = $derived.by(() => {
    const n = 36;
    if (!wave.length) return Array.from({ length: n }, (_, i) => 0.3 + 0.5 * Math.abs(Math.sin(i * 1.7 + msg.ts)));
    const max = Math.max(...wave, 1);
    return Array.from({ length: n }, (_, i) => Math.max(0.12, (wave[Math.floor((i * wave.length) / n)] ?? 0) / max));
  });

  function toggle() {
    if (!audio) return;
    if (playing) audio.pause();
    else audio.play();
  }

  async function openFile() {
    await app.run(() => shell("media_open", { uri: url }));
  }

  function openViewOnce() {
    const room = app.rooms.find((r) => r.id === roomId) ?? app.archived.find((r) => r.id === roomId);
    app.snapPlayer = { roomId, name: msg.sender_name || room?.name || "", avatar: room?.avatar ?? "", snaps: [msg], chat: false };
  }

  let geo = $derived.by(() => {
    const g: string = msg.content?.geo_uri ?? "";
    const m = /geo:([-\d.]+),([-\d.]+)/.exec(g);
    return m ? { lat: +m[1], lon: +m[2] } : null;
  });
</script>

{#if viewOnce}
  <!-- View once: Snapchat's Snaps, WhatsApp's and Messenger's disappearing photos. -->
  {#if viewOnce === "sent" || msg.mine}
    <div class="vo dim-vo" class:mine={msg.mine}><span class="mark sent" class:video={type === "m.video"}></span><span>{snap ? t("Snap sent") : t("View once %1", what)}</span></div>
  {:else if viewOnce === "phone_only"}
    <div class="vo dim-vo">
      <Eye size={18} />
      <span class="vo-text"><b>{snap ? "Snap" : t("View once message")}</b><small>{t("Open it on your phone: it is never sent to linked devices.")}</small></span>
    </div>
  {:else if viewOnce === "opened"}
    <div class="vo dim-vo"><span class="mark" class:video={type === "m.video"}></span><span>{t("Opened")}</span></div>
  {:else if canOpen(msg) && snap}
    <!-- A Snap to open: a card of a phone screen's shape, as Snapchat's own. -->
    <button class="snap-card" class:video={type === "m.video"} onclick={openViewOnce}>
      <span class="mark full big" class:video={type === "m.video"}></span>
      <b>{snap.can_replay ? t("Click to replay the Snap") : t("Click to view the Snap")}</b>
    </button>
  {:else if canOpen(msg)}
    <button class="vo" class:snap={!!snap} onclick={openViewOnce}>
      <span class="mark full" class:video={type === "m.video"}></span>
      <span>{snap ? (snap.can_replay ? t("Click to replay the Snap") : t("Click to view the Snap")) : t("View once %1 · click to open", what)}</span>
    </button>
  {/if}
{:else if type === "m.image" || type === "sticker"}
  <button class="pic" class:sticker={type === "sticker"} style="width:{box.w}px;aspect-ratio:{box.w}/{box.h}" onclick={() => type !== "sticker" && onopen(msg)}>
    <img src={mediaSrc(url || thumb)} alt={msg.content.body ?? ""} loading="lazy" draggable="false" />
  </button>
{:else if type === "m.video"}
  <!-- svelte-ignore a11y_media_has_caption -->
  <video class="vid" style="width:{box.w}px;aspect-ratio:{box.w}/{box.h}" src={mediaSrc(url)} poster={thumb ? mediaSrc(thumb) : undefined} controls preload="metadata"></video>
{:else if type === "m.audio"}
  <div class="audio" class:voice={isVoice(msg)}>
    <button class="play" aria-label={playing ? "pause" : "play"} onclick={toggle}>
      {#if playing}<Pause size={16} weight="fill" />{:else}<Play size={16} weight="fill" />{/if}
    </button>
    <div class="bars">
      {#each bars as b, i}
        <i class:past={total > 0 && i / bars.length < pos / total} style="height:{Math.round(b * 22) + 3}px"></i>
      {/each}
    </div>
    <span class="dur">{duration((playing || pos > 0 ? pos : total || info.duration / 1000 || 0) * 1000)}</span>
    {#if voice && !transcript}
      <button class="tx" aria-label={t("Transcribe")} title={t("Transcribe")} disabled={running != null} onclick={() => transcripts.request(roomId, msg)}>
        {#if running != null}<Spinner size={13} />{:else}<Subtitles size={16} />{/if}
      </button>
    {/if}
    <audio
      bind:this={audio}
      src={mediaSrc(url)}
      preload="metadata"
      onplay={() => (playing = true)}
      onpause={() => (playing = false)}
      onended={() => {
        playing = false;
        pos = 0;
      }}
      ontimeupdate={(e) => (pos = (e.currentTarget as HTMLAudioElement).currentTime)}
      onloadedmetadata={(e) => (total = (e.currentTarget as HTMLAudioElement).duration || 0)}
    ></audio>
  </div>
  {#if voice && (transcript || failed || running)}
    <div class="transcript">
      {#if transcript}<span class="ttext">{transcript}</span>
      {:else if running}<span class="tnote">{t("Transcribing…")} {running} %</span>{/if}
      {#if failed}<span class="tnote">{failed}</span>{/if}
    </div>
  {/if}
{:else if type === "m.file"}
  <button class="file" onclick={openFile}>
    <span class="fi"><FileText size={22} /></span>
    <span class="fmeta">
      <span class="fname ellipsis">{msg.content.filename || msg.content.body || t("File")}</span>
      <span class="fsize">{humanSize(info.size ?? 0)}</span>
    </span>
  </button>
{:else if type === "m.location" && geo}
  <a class="loc" href="https://www.openstreetmap.org/?mlat={geo.lat}&mlon={geo.lon}#map=16/{geo.lat}/{geo.lon}" target="_blank" rel="noreferrer">
    <MapPin size={20} weight="fill" />
    <span>{msg.content.body || t("Location")}</span>
  </a>
{/if}

<style>
  .tx {
    width: 28px;
    height: 28px;
    margin-left: 2px;
    border-radius: 8px;
    display: flex;
    align-items: center;
    justify-content: center;
    flex: none;
    background: color-mix(in srgb, currentColor 12%, transparent);
    opacity: 0.9;
  }
  .tx:hover:not(:disabled) {
    background: color-mix(in srgb, currentColor 20%, transparent);
  }
  .transcript {
    display: flex;
    flex-direction: column;
    gap: 2px;
    max-width: 300px;
    padding: 0 12px 8px;
  }
  .ttext {
    font-size: 14px;
    user-select: text;
    white-space: pre-wrap;
  }
  .tnote {
    font-size: 11.5px;
    opacity: 0.75;
  }
  .pic {
    display: block;
    /* A narrow window shrinks the picture, its shape kept (aspect-ratio). */
    max-width: min(100%, 62cqi);
    height: auto;
    border-radius: 16px;
    overflow: hidden;
    background: var(--fill);
  }
  .pic img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    display: block;
  }
  .pic.sticker {
    background: none;
  }
  .pic.sticker img {
    object-fit: contain;
  }
  .vid {
    max-width: min(100%, 62cqi);
    height: auto;
    border-radius: 16px;
    background: #000;
    display: block;
  }
  .audio {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 7px 12px 7px 7px;
    min-width: 220px;
  }
  .play {
    width: 30px;
    height: 30px;
    border-radius: 50%;
    display: flex;
    align-items: center;
    justify-content: center;
    background: currentColor;
    flex: none;
  }
  .play :global(svg) {
    color: var(--play-icon, var(--window));
  }
  .bars {
    display: flex;
    align-items: center;
    gap: 2px;
    height: 26px;
    flex: 1;
    min-width: 0;
    overflow: hidden;
  }
  .bars i {
    width: 3px;
    flex: none;
    border-radius: 2px;
    background: currentColor;
    opacity: 0.35;
  }
  .bars i.past {
    opacity: 1;
  }
  .dur {
    flex: none;
    font-size: 11.5px;
    font-variant-numeric: tabular-nums;
    opacity: 0.8;
  }
  .file {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 9px 12px;
    min-width: 220px;
    max-width: 320px;
    text-align: left;
  }
  .fi {
    width: 38px;
    height: 38px;
    border-radius: 9px;
    background: color-mix(in srgb, currentColor 14%, transparent);
    display: flex;
    align-items: center;
    justify-content: center;
    flex: none;
  }
  .fmeta {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  .fname {
    font-weight: 500;
  }
  .fsize {
    font-size: 11.5px;
    opacity: 0.7;
  }
  .loc {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 10px 14px;
    color: inherit;
  }
  .vo {
    display: flex;
    align-items: center;
    gap: 9px;
    padding: 10px 14px;
    font-weight: 500;
    text-align: left;
  }
  .vo.snap {
    font-weight: 600;
  }
  .dim-vo {
    opacity: 0.75;
  }
  .vo-text {
    display: flex;
    flex-direction: column;
  }
  .vo-text small {
    font-weight: 400;
    font-size: 11.5px;
    opacity: 0.8;
  }
  .snap-card {
    width: 168px;
    max-width: 100%;
    aspect-ratio: 9 / 16;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 8px;
    padding: 16px;
    border-radius: 16px;
    text-align: center;
    font-size: 13px;
    color: var(--text);
    background:
      radial-gradient(120% 80% at 50% 0%, color-mix(in srgb, #f23c57 22%, transparent), transparent 70%),
      color-mix(in srgb, var(--text) 7%, var(--window));
    border: 1px solid color-mix(in srgb, #f23c57 35%, transparent);
    transition: transform 0.18s cubic-bezier(0.2, 0.8, 0.2, 1), box-shadow 0.18s;
  }
  .snap-card.video {
    background:
      radial-gradient(120% 80% at 50% 0%, color-mix(in srgb, #9b55e5 24%, transparent), transparent 70%),
      color-mix(in srgb, var(--text) 7%, var(--window));
    border-color: color-mix(in srgb, #9b55e5 40%, transparent);
  }
  .snap-card:hover {
    transform: translateY(-2px);
    box-shadow: var(--shadow-soft);
  }
  .mark.big {
    width: 26px;
    height: 26px;
    border-radius: 6px;
    border-width: 3px;
  }
  /* Snapchat's marks: a square for a photo, purple for a video; filled until it is opened. */
  .mark {
    width: 12px;
    height: 12px;
    border-radius: 3px;
    border: 2px solid #f23c57;
    flex: none;
  }
  .mark.video {
    border-color: #9b55e5;
  }
  .mark.full {
    background: #f23c57;
  }
  .mark.full.video {
    background: #9b55e5;
  }
  .mark.sent {
    border-radius: 0;
    border: none;
    width: 0;
    height: 0;
    border-top: 6px solid transparent;
    border-bottom: 6px solid transparent;
    border-left: 11px solid #f23c57;
  }
  .mark.sent.video {
    border-left-color: #9b55e5;
  }
  /* In our own (blue) bubble the arrow is white: red on blue doesn't read. */
  .mine .mark.sent,
  .mine .mark.sent.video {
    border-left-color: currentColor;
  }
  .vo.mine.dim-vo {
    opacity: 0.9;
  }
</style>
