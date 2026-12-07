<script lang="ts">
  // One story posted to several accounts at once (Android's StoryComposer): a photo, a video or
  // text on a colour, a simple editor (whole or filling the frame, text over it), then the
  // accounts to post it with (each network's default account chosen first), with Instagram's
  // music, mentions and close friends. Posted one account after the other, with a short pause
  // between them, each with its progress, its error and a retry.
  import { onDestroy, onMount } from "svelte";
  import { errText } from "../util/said";
  import { api } from "../engine/models";
  import { localBlobSrc, mediaSrc, networkName } from "../engine/networks";
  import { inTauri, parse, pickFile, tempFile } from "../engine/transport";
  import { toast } from "../state/toast.svelte";
  import { t } from "../i18n";
  import { app } from "../state/app.svelte";
  import Avatar from "../ui/Avatar.svelte";
  import Modal from "../ui/Modal.svelte";
  import NetworkGlyph from "../ui/NetworkGlyph.svelte";
  import Spinner from "../ui/Spinner.svelte";
  import Switch from "../ui/Switch.svelte";
  import Segmented from "../ui/Segmented.svelte";
  import X from "phosphor-svelte/lib/X";
  import ImageSquare from "phosphor-svelte/lib/ImageSquare";
  import TextT from "phosphor-svelte/lib/TextT";
  import MusicNotes from "phosphor-svelte/lib/MusicNotes";
  import At from "phosphor-svelte/lib/At";
  import Play from "phosphor-svelte/lib/Play";
  import Stop from "phosphor-svelte/lib/Stop";
  import Check from "phosphor-svelte/lib/Check";
  import WarningCircle from "phosphor-svelte/lib/WarningCircle";
  import Star from "phosphor-svelte/lib/Star";

  let { network = "", onclose }: { network?: string; onclose: (posted: boolean) => void } = $props();

  interface Target {
    network: string;
    network_name: string;
    login_id: string;
    name: string;
    default: boolean;
    supported: boolean;
    photo: boolean;
    video: boolean;
    text: boolean;
    music: boolean;
    mentions: boolean;
    close_friends: boolean;
    reason: string;
  }
  interface Track {
    id: string;
    cluster_id: string;
    title: string;
    artist: string;
    duration_ms: number;
    cover: string;
    preview: string;
    highlights: number[];
    explicit: boolean;
    uses: string;
    session: string;
  }
  interface Person {
    user_id: string;
    username: string;
    name: string;
    pic: string;
  }
  type Sent = { s: "waiting" | "posting" | "done" | "failed"; why?: string };

  const W = 1080;
  const H = 1920;
  const COLOURS = ["#2E6EA0", "#111111", "#D62976", "#962FBF", "#1BB841", "#FA7E1E", "#F5F5F5"];
  const key = (x: Target) => x.network + "/" + x.login_id;

  let targets = $state<Target[]>([]);
  let loadingTargets = $state(true);
  let chosen = $state<Record<string, boolean>>({});
  let media = $state<{ path: string; src: string; video: boolean } | null>(null);
  let fill = $state(true);
  let text = $state("");
  let bg = $state(COLOURS[0]);
  let track = $state<{ t: Track; start: number } | null>(null);
  let people = $state<Person[]>([]);
  let closeFriends = $state(false);
  let picking = $state<"music" | "mention" | null>(null);
  let posting = $state(false);
  let sent = $state<Record<string, Sent>>({});
  let prepared: any = null;

  let canvas = $state<HTMLCanvasElement | null>(null);
  let image: HTMLImageElement | null = null;

  let selected = $derived(targets.filter((x) => chosen[key(x)] && x.supported));
  let igLogin = $derived(selected.find((x) => x.network === "instagram")?.login_id ?? null);
  let igTarget = $derived(selected.find((x) => x.network === "instagram") ?? null);
  let textOnly = $derived(media == null);
  let video = $derived(!!media?.video);
  let busy = $derived(Object.values(sent).some((s) => s.s === "posting" || s.s === "waiting"));
  /** What the chosen accounts can't take of this story (a video where only photos go…). */
  let blocked = $derived(selected.filter((x) => (video && !x.video) || (!video && !x.photo && !(textOnly && x.text))));
  let ready = $derived(selected.length > 0 && blocked.length === 0 && (media != null || text.trim().length > 0));

  onMount(async () => {
    const list = parse<Target[]>(await api.storyTargets().catch(() => "[]"), []);
    targets = list;
    const c: Record<string, boolean> = {};
    for (const x of list) if (x.supported && x.default && (!network || x.network === network)) c[key(x)] = true;
    chosen = c;
    loadingTargets = false;
  });

  onDestroy(() => stopSong());

  // ---- The picture ----

  async function pick() {
    if (inTauri) {
      const path = await pickFile({ name: t("Photo or video"), extensions: ["jpg", "jpeg", "png", "webp", "mp4", "mov", "m4v"] });
      if (!path) return;
      // A blob of the page's own origin: drawn on the story's canvas, it doesn't taint it.
      const src = await localBlobSrc(path).catch((e) => {
        toast(errText(e), "error");
        return "";
      });
      if (src) setMedia(path, src, /\.(mp4|mov|m4v)$/i.test(path));
    } else {
      // A plain browser (working on the screens): a file input, shown only.
      const input = document.createElement("input");
      input.type = "file";
      input.accept = "image/*,video/*";
      input.onchange = () => {
        const f = input.files?.[0];
        if (f) setMedia(f.name, URL.createObjectURL(f), f.type.startsWith("video/"));
      };
      input.click();
    }
  }

  function setMedia(path: string, src: string, isVideo: boolean) {
    media = { path, src, video: isVideo };
    prepared = null;
    image = null;
    if (isVideo) {
      track = null;
      return;
    }
    const img = new Image();
    img.onload = () => {
      image = img;
      draw();
    };
    img.src = src;
  }

  function wrap(ctx: CanvasRenderingContext2D, s: string, max: number): string[] {
    const lines: string[] = [];
    for (const para of s.split("\n")) {
      let line = "";
      for (const word of para.split(/\s+/)) {
        const tryLine = line ? line + " " + word : word;
        if (ctx.measureText(tryLine).width > max && line) {
          lines.push(line);
          line = word;
        } else line = tryLine;
      }
      lines.push(line);
    }
    return lines;
  }

  /** Draws the story's picture, 1080×1920, and says where each mentioned name is. */
  function draw(): { user_id: string; x: number; y: number; width: number; height: number }[] {
    const c = canvas;
    if (!c) return [];
    const ctx = c.getContext("2d")!;
    ctx.fillStyle = bg;
    ctx.fillRect(0, 0, W, H);
    if (image && !video) {
      const sw = image.naturalWidth;
      const sh = image.naturalHeight;
      const k = fill ? Math.max(W / sw, H / sh) : Math.min(W / sw, H / sh);
      const w = sw * k;
      const h = sh * k;
      ctx.imageSmoothingQuality = "high";
      ctx.drawImage(image, (W - w) / 2, (H - h) / 2, w, h);
    }
    const s = text.trim();
    if (s && !video) {
      const size = s.length > 80 ? 64 : 88;
      ctx.font = `700 ${size}px ${getComputedStyle(document.documentElement).getPropertyValue("--font-display") || "sans-serif"}`;
      ctx.textAlign = "center";
      ctx.textBaseline = "middle";
      ctx.fillStyle = bg.toUpperCase() === "#F5F5F5" && !image ? "#000000" : "#FFFFFF";
      ctx.shadowColor = "rgba(0,0,0,0.4)";
      ctx.shadowBlur = 8;
      ctx.shadowOffsetY = 2;
      const lines = wrap(ctx, s, W - 160);
      const lh = size * 1.22;
      let y = H / 2 - ((lines.length - 1) * lh) / 2;
      for (const l of lines) {
        ctx.fillText(l, W / 2, y);
        y += lh;
      }
      ctx.shadowColor = "transparent";
    }
    const places: { user_id: string; x: number; y: number; width: number; height: number }[] = [];
    if (igLogin && !video) {
      ctx.font = "700 52px sans-serif";
      ctx.textAlign = "left";
      ctx.textBaseline = "alphabetic";
      let y = H - 260 - (people.length - 1) * 110;
      for (const p of people) {
        const label = "@" + p.username;
        const tw = ctx.measureText(label).width;
        const r = { x: W / 2 - tw / 2 - 30, y: y - 62, w: tw + 60, h: 90 };
        ctx.fillStyle = "rgba(255,255,255,0.9)";
        ctx.beginPath();
        ctx.roundRect(r.x, r.y, r.w, r.h, 20);
        ctx.fill();
        ctx.fillStyle = "#8A3AB9";
        ctx.fillText(label, W / 2 - tw / 2, y);
        places.push({ user_id: p.user_id, x: (r.x + r.w / 2) / W, y: (r.y + r.h / 2) / H, width: r.w / W, height: r.h / H });
        y += 110;
      }
    }
    return places;
  }

  $effect(() => {
    // Redrawn whenever what it shows changes.
    void [text, bg, fill, people.length, igLogin, media, canvas];
    prepared = null;
    draw();
  });

  // ---- Instagram's music ----

  let musicTab = $state("for_you");
  let musicQuery = $state("");
  let songs = $state<Track[] | null>(null);
  let songsError = $state("");
  let playing = $state<string | null>(null);
  let clipFor = $state<Track | null>(null);
  let clipStart = $state(0);
  let audio: HTMLAudioElement | null = null;
  let musicTimer: ReturnType<typeof setTimeout> | null = null;

  function loadSongs() {
    const login = igLogin;
    if (!login) return;
    songs = null;
    songsError = "";
    clearTimeout(musicTimer!);
    const q = musicQuery.trim();
    musicTimer = setTimeout(
      async () => {
        try {
          const s = q ? await api.instagramMusicSearch(login, q) : await api.instagramMusicSuggestions(login, musicTab);
          songs = parse<Track[]>(s, []);
        } catch (e) {
          songsError = e ? errText(e) : t("Instagram didn't send the songs");
          songs = [];
        }
      },
      q ? 400 : 0,
    );
  }
  $effect(() => {
    if (picking !== "music") return;
    void [musicTab, musicQuery];
    loadSongs();
  });

  function stopSong() {
    audio?.pause();
    audio = null;
    playing = null;
  }
  function play(s: Track, from = 0) {
    if (playing === s.id && from === 0) return stopSong();
    stopSong();
    if (!s.preview) return;
    audio = new Audio(s.preview);
    audio.currentTime = from / 1000;
    audio.onended = () => (playing = null);
    audio.play().catch(() => app.run(() => Promise.reject(t("This song can't be played."))));
    playing = s.id;
  }
  function chooseSong(s: Track) {
    const max = Math.max(0, s.duration_ms - 15_000);
    clipStart = Math.min(s.highlights?.[0] ?? 0, max);
    clipFor = s;
  }

  // ---- Mentions ----

  let mentionQuery = $state("");
  let found = $state<Person[]>([]);
  let searching = $state(false);
  let mentionTimer: ReturnType<typeof setTimeout> | null = null;
  $effect(() => {
    if (picking !== "mention") return;
    const q = mentionQuery.trim();
    const login = igLogin;
    clearTimeout(mentionTimer!);
    if (!q || !login) {
      found = [];
      return;
    }
    searching = true;
    mentionTimer = setTimeout(async () => {
      found = parse<Person[]>(await api.instagramMentionSearch(login, q).catch(() => "[]"), []);
      searching = false;
    }, 350);
  });

  // ---- Posting ----

  async function blobOfCanvas(): Promise<Blob> {
    return await new Promise((ok, ko) => canvas!.toBlob((b) => (b ? ok(b) : ko(t("This photo or video can't be read."))), "image/jpeg", 0.92));
  }

  /** A video's first picture (JPEG), size and length, read in the page. */
  async function videoInfo(src: string) {
    const v = document.createElement("video");
    v.muted = true;
    v.src = src;
    await new Promise((ok, ko) => {
      v.onloadeddata = ok;
      v.onerror = () => ko(t("This video can't be read."));
    });
    v.currentTime = 0.05;
    await new Promise((ok) => (v.onseeked = ok));
    const c = document.createElement("canvas");
    c.width = v.videoWidth;
    c.height = v.videoHeight;
    c.getContext("2d")!.drawImage(v, 0, 0);
    const blob: Blob = await new Promise((ok) => c.toBlob((b) => ok(b!), "image/jpeg", 0.9));
    const cover = inTauri ? await tempFile("story-cover.jpg", blob) : "";
    return { cover, w: v.videoWidth, h: v.videoHeight, ms: Math.round(v.duration * 1000) };
  }

  /** The story, made once for every account. */
  async function story(): Promise<any> {
    if (prepared) return prepared;
    const o: any = {};
    const m = media;
    if (!m || !m.video) {
      const places = draw();
      const path = inTauri ? await tempFile("story.jpg", await blobOfCanvas()) : "story.jpg";
      o.path = path;
      o.mentions = places;
    } else {
      const info = await videoInfo(m.src);
      Object.assign(o, { path: m.path, video: true, w: info.w, h: info.h, duration_ms: info.ms, cover: info.cover, text: text.trim() });
    }
    o.close_friends = closeFriends;
    if (track && !m?.video) {
      const s = track.t;
      o.music = { id: s.id, cluster_id: s.cluster_id, title: s.title, artist: s.artist, start_ms: track.start, clip_ms: 15_000, session: s.session };
    }
    prepared = o;
    return o;
  }

  function argbOf(hex: string): number {
    return (0xff000000 | parseInt(hex.slice(1), 16)) >>> 0;
  }

  async function send(x: Target, base: any) {
    sent[key(x)] = { s: "posting" };
    // A WhatsApp text status stays text (the others post its picture).
    let s: any;
    if (x.network === "whatsapp" && textOnly) s = { text: text.trim(), bg_argb: argbOf(bg) };
    else {
      s = JSON.parse(JSON.stringify(base));
      if (x.network !== "instagram") {
        delete s.music;
        delete s.mentions;
      }
      if (!x.close_friends) delete s.close_friends;
      if (!("text" in s)) s.text = "";
    }
    try {
      await api.postStory(x.network, x.login_id, JSON.stringify(s));
      sent[key(x)] = { s: "done" };
    } catch (e) {
      sent[key(x)] = { s: "failed", why: e ? errText(e) : t("It didn't work.") };
    }
  }

  async function postAll() {
    const list = selected.slice();
    stopSong();
    posting = true;
    for (const x of list) sent[key(x)] = { s: "waiting" };
    let base: any;
    try {
      base = await story();
    } catch (e) {
      for (const x of list) sent[key(x)] = { s: "failed", why: e ? errText(e) : t("This photo or video can't be read.") };
      return;
    }
    for (let i = 0; i < list.length; i++) {
      // A pause between accounts, a little different each time, as a person would take.
      if (i > 0) await new Promise((r) => setTimeout(r, 1500 + Math.random() * 2500));
      await send(list[i], base);
    }
  }

  function close() {
    if (busy) return;
    onclose(Object.values(sent).some((s) => s.s === "done"));
  }

  const clock = (ms: number) => {
    const s = Math.floor(ms / 1000);
    return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
  };
</script>

<Modal onclose={close} width={860} title={t("New story")}>
  {#if posting}
    <div class="progress">
      {#each targets.filter((x) => sent[key(x)]) as x (key(x))}
        {@const st = sent[key(x)]}
        <div class="prow">
          <NetworkGlyph network={x.network} size={26} />
          <div class="grow">
            <div class="ellipsis">{x.name || x.network_name}</div>
            <div class="sub" class:err={st.s === "failed"}>
              {st.s === "waiting" ? t("Waiting…") : st.s === "posting" ? t("Posting…") : st.s === "done" ? t("Posted") : st.why}
            </div>
          </div>
          {#if st.s === "posting"}<Spinner size={18} />
          {:else if st.s === "done"}<span class="ok"><Check size={18} weight="bold" /></span>
          {:else if st.s === "failed"}
            <button class="btn small" disabled={busy} onclick={async () => send(x, await story())}>{t("Retry")}</button>
          {/if}
        </div>
      {/each}
      <div class="actions">
        <button class="btn primary" disabled={busy} onclick={close}>{t("Done")}</button>
      </div>
    </div>
  {:else}
    <div class="composer">
      <div class="left">
        <div class="frame" style="background:{bg}">
          <canvas bind:this={canvas} width={W} height={H} class:hide={video}></canvas>
          {#if media?.video}
            <!-- svelte-ignore a11y_media_has_caption -->
            <video src={media.src} autoplay muted loop playsinline class:fit={!fill}></video>
            {#if text.trim()}<div class="caption">{text.trim()}</div>{/if}
          {/if}
          {#if !media && !text.trim()}
            <div class="hint">{t("Pick a photo or a video, or write a text")}</div>
          {/if}
          {#if track}
            <div class="song"><MusicNotes size={13} weight="fill" /> <span class="ellipsis">{track.t.title} · {track.t.artist}</span></div>
          {/if}
        </div>
        <div class="tools">
          <button class="btn" onclick={pick}><ImageSquare size={15} /> {media ? t("Change") : t("Photo or video")}</button>
          {#if media}
            <button class="btn" onclick={() => (media = null)}><TextT size={15} /> {t("Text only")}</button>
          {/if}
        </div>
        {#if media && !video}
          <Segmented value={fill ? "fill" : "fit"} options={[{ id: "fill", label: t("Fill") }, { id: "fit", label: t("Whole") }]} onchange={(v) => (fill = v === "fill")} />
        {/if}
      </div>

      <div class="right">
        <textarea
          class="field area"
          rows="3"
          maxlength="300"
          placeholder={video ? t("Caption (WhatsApp and Telegram)") : t("Text on the story")}
          bind:value={text}
        ></textarea>
        {#if !video}
          <div class="colours">
            {#each COLOURS as c (c)}
              <button class="dot" class:on={bg === c} style="background:{c}" aria-label={c} onclick={() => (bg = c)}></button>
            {/each}
          </div>
        {/if}

        <div class="section-title">{t("Post with")}</div>
        {#if loadingTargets}
          <div class="center"><Spinner /></div>
        {:else if targets.length === 0}
          <p class="dim">{t("No account can post stories yet.")}</p>
        {:else}
          <div class="group">
            {#each targets as x (key(x))}
              <label class="row" class:off={!x.supported}>
                <NetworkGlyph network={x.network} size={22} />
                <span class="grow">
                  {x.name || x.network_name}
                  <span class="sub">
                    {#if !x.supported}{x.reason || t("Not available")}
                    {:else}{x.network_name}{#if x.default && app.multiAccount(x.network)} · {t("Default")}{/if}{#if (video && !x.video) || (!video && !x.photo && !(textOnly && x.text))} · <span class="warn">{video ? t("No videos here") : t("No photos here")}</span>{/if}
                    {/if}
                  </span>
                </span>
                <input type="checkbox" disabled={!x.supported} bind:checked={chosen[key(x)]} />
              </label>
            {/each}
          </div>
        {/if}

        {#if igTarget}
          <div class="section-title">Instagram</div>
          <div class="group">
            {#if !video && igTarget.music}
              <div class="row">
                <MusicNotes size={18} />
                <span class="grow">{track ? `${track.t.title} · ${clock(track.start)}` : t("Music")}</span>
                {#if track}<button class="icon-btn" aria-label={t("Remove")} onclick={() => (track = null)}><X size={15} /></button>{/if}
                <button class="btn small" onclick={() => (picking = "music")}>{track ? t("Change") : t("Add")}</button>
              </div>
            {/if}
            {#if !video && igTarget.mentions}
              <div class="row">
                <At size={18} />
                <span class="grow">
                  {#if people.length}
                    <span class="chips">
                      {#each people as p (p.user_id)}
                        <span class="chip">@{p.username}<button aria-label={t("Remove")} onclick={() => (people = people.filter((x) => x.user_id !== p.user_id))}><X size={11} /></button></span>
                      {/each}
                    </span>
                  {:else}{t("Mention people")}{/if}
                </span>
                <button class="btn small" disabled={people.length >= 5} onclick={() => ((mentionQuery = ""), (picking = "mention"))}>{t("Add")}</button>
              </div>
            {/if}
            {#if igTarget.close_friends}
              <div class="row">
                <Star size={18} weight="fill" color="#1BB841" />
                <span class="grow">{t("Close friends only")}</span>
                <Switch checked={closeFriends} onchange={(v) => ((closeFriends = v), (prepared = null))} />
              </div>
            {/if}
          </div>
        {/if}

        {#if blocked.length}
          <p class="warn-line"><WarningCircle size={14} /> {t("Some chosen accounts can't take this story.")}</p>
        {/if}
        <div class="actions">
          <button class="btn" onclick={close}>{t("Cancel")}</button>
          <button class="btn primary" disabled={!ready} onclick={postAll}>
            {selected.length > 1 ? t("Post to %1 accounts", String(selected.length)) : t("Post")}
          </button>
        </div>
      </div>
    </div>
  {/if}
</Modal>

{#if picking === "music"}
  <Modal onclose={() => ((picking = null), stopSong())} width={520} title={t("Add music")}>
    <input class="field" placeholder={t("Search for a song")} bind:value={musicQuery} />
    {#if !musicQuery.trim()}
      <div class="tabs">
        <Segmented
          bind:value={musicTab}
          options={[
            { id: "for_you", label: t("For you") },
            { id: "trending", label: t("Popular") },
            { id: "saved", label: t("Saved") },
          ]}
        />
      </div>
    {/if}
    <div class="songs">
      {#if songs == null}
        <div class="center"><Spinner /></div>
      {:else if songs.length === 0}
        <div class="center dim">{songsError || t("No songs.")}</div>
      {:else}
        {#each songs as s (s.id)}
          <div class="song-row">
            <button class="song-main" onclick={() => chooseSong(s)}>
              {#if s.cover}<img src={mediaSrc(s.cover)} alt="" />{:else}<span class="nocover"><MusicNotes size={18} /></span>{/if}
              <span class="grow">
                <span class="ellipsis b">{s.title}{#if s.explicit} 🅴{/if}</span>
                <span class="ellipsis sub">{[s.artist, s.uses, s.duration_ms > 0 ? clock(s.duration_ms) : ""].filter(Boolean).join(" · ")}</span>
              </span>
            </button>
            {#if s.preview}
              <button class="icon-btn" aria-label={t("Listen")} onclick={() => play(s)}>
                {#if playing === s.id}<Stop size={16} weight="fill" />{:else}<Play size={16} weight="fill" />{/if}
              </button>
            {/if}
          </div>
        {/each}
      {/if}
    </div>
  </Modal>
{/if}

{#if clipFor}
  {@const s = clipFor}
  {@const max = Math.max(0, s.duration_ms - 15_000)}
  <Modal onclose={() => (clipFor = null)} width={420} title={s.title}>
    <p>{t("The story plays 15 seconds from %1.", clock(clipStart))}</p>
    {#if max > 0}
      <input type="range" min="0" max={max} step="500" bind:value={clipStart} onchange={() => play(s, clipStart)} />
    {/if}
    {#if s.highlights?.length}
      <div class="chips">
        {#each s.highlights.filter((h) => h <= max) as h (h)}
          <button class="chip-btn" class:on={clipStart === h} onclick={() => ((clipStart = h), play(s, h))}>{clock(h)}</button>
        {/each}
      </div>
    {/if}
    <div class="actions">
      <button class="btn" onclick={() => (clipFor = null)}>{t("Cancel")}</button>
      <button
        class="btn primary"
        onclick={() => {
          track = { t: s, start: clipStart };
          prepared = null;
          clipFor = null;
          picking = null;
          stopSong();
        }}>{t("Use")}</button
      >
    </div>
  </Modal>
{/if}

{#if picking === "mention"}
  <Modal onclose={() => (picking = null)} width={440} title={t("Mention someone")}>
    <!-- svelte-ignore a11y_autofocus -->
    <input class="field" autofocus placeholder={t("Search Instagram")} bind:value={mentionQuery} />
    <div class="songs">
      {#if searching}<div class="center"><Spinner /></div>{/if}
      {#each found as p (p.user_id)}
        <button
          class="song-main"
          onclick={() => {
            if (!people.some((x) => x.user_id === p.user_id)) people = [...people, p];
            picking = null;
          }}
        >
          <Avatar name={p.name || p.username} src={p.pic} size={36} />
          <span class="grow">
            <span class="ellipsis b">{p.username}</span>
            <span class="ellipsis sub">{p.name}</span>
          </span>
        </button>
      {/each}
    </div>
  </Modal>
{/if}

<style>
  .composer {
    display: flex;
    gap: 22px;
    min-height: 0;
  }
  .left {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 10px;
    flex: none;
  }
  .frame {
    position: relative;
    width: 252px;
    aspect-ratio: 9 / 16;
    border-radius: 18px;
    overflow: hidden;
    box-shadow: var(--shadow);
  }
  canvas,
  video {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
  }
  canvas.hide {
    visibility: hidden;
  }
  video {
    object-fit: cover;
  }
  video.fit {
    object-fit: contain;
  }
  .caption {
    position: absolute;
    left: 10px;
    right: 10px;
    bottom: 14px;
    color: #fff;
    text-align: center;
    font-size: 13px;
    text-shadow: 0 1px 4px rgba(0, 0, 0, 0.6);
  }
  .hint {
    position: absolute;
    inset: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 24px;
    color: #fff;
    text-align: center;
    font-size: 14px;
    font-weight: 500;
  }
  .song {
    position: absolute;
    top: 10px;
    left: 10px;
    right: 10px;
    display: flex;
    align-items: center;
    gap: 5px;
    padding: 5px 9px;
    border-radius: 99px;
    background: rgba(0, 0, 0, 0.45);
    color: #fff;
    font-size: 11.5px;
    backdrop-filter: blur(10px);
  }
  .tools {
    display: flex;
    gap: 6px;
  }
  .right {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 8px;
    overflow-y: auto;
    max-height: calc(100vh - 160px);
    padding-right: 2px;
  }
  .area {
    resize: none;
    font: inherit;
  }
  .colours {
    display: flex;
    gap: 8px;
  }
  .dot {
    width: 24px;
    height: 24px;
    border-radius: 50%;
    border: 1px solid var(--separator);
  }
  .dot.on {
    outline: 2.5px solid var(--blue);
    outline-offset: 2px;
  }
  .row.off {
    opacity: 0.55;
  }
  label.row {
    cursor: pointer;
  }
  input[type="checkbox"] {
    width: 18px;
    height: 18px;
    accent-color: var(--blue);
  }
  .warn {
    color: var(--orange);
  }
  .warn-line {
    display: flex;
    align-items: center;
    gap: 6px;
    color: var(--orange);
    font-size: 12px;
    margin: 0;
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: 5px;
  }
  .chip {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    padding: 2px 4px 2px 8px;
    border-radius: 99px;
    background: var(--fill);
    font-size: 12px;
  }
  .chip button {
    display: flex;
    padding: 2px;
    border-radius: 50%;
  }
  .chip-btn {
    padding: 4px 10px;
    border-radius: 99px;
    background: var(--fill);
    font-size: 12px;
  }
  .chip-btn.on {
    background: var(--blue);
    color: #fff;
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    margin-top: auto;
    padding-top: 8px;
  }
  .tabs {
    margin: 8px 0 2px;
  }
  .songs {
    display: flex;
    flex-direction: column;
    gap: 2px;
    margin-top: 8px;
    max-height: 52vh;
    overflow-y: auto;
  }
  .song-row {
    display: flex;
    align-items: center;
    gap: 4px;
  }
  .song-main {
    flex: 1;
    min-width: 0;
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 6px;
    border-radius: 10px;
    text-align: left;
  }
  .song-main:hover {
    background: var(--hover);
  }
  .song-main img {
    width: 42px;
    height: 42px;
    border-radius: 6px;
    object-fit: cover;
    background: var(--fill);
  }
  .nocover {
    width: 42px;
    height: 42px;
    border-radius: 6px;
    flex: none;
    display: flex;
    align-items: center;
    justify-content: center;
    background: linear-gradient(135deg, #a24bff, #ff3b86);
    color: #fff;
  }
  .grow {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
  }
  .b {
    font-weight: 600;
  }
  .sub {
    font-size: 11.5px;
    color: var(--text-2);
  }
  .sub.err {
    color: var(--red);
  }
  .center {
    display: flex;
    justify-content: center;
    padding: 24px;
  }
  input[type="range"] {
    width: 100%;
    accent-color: var(--blue);
  }
  .progress {
    display: flex;
    flex-direction: column;
    gap: 6px;
    min-width: 360px;
  }
  .prow {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 8px 4px;
  }
  .ok {
    color: var(--green);
    display: flex;
  }
  .btn.small {
    padding: 4px 10px;
    font-size: 12px;
  }
  @media (max-width: 720px) {
    .composer {
      flex-direction: column;
      align-items: stretch;
    }
  }
</style>
