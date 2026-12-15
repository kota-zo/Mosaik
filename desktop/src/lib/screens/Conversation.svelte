<script lang="ts">
  import { cached, remember } from "../state/timelines";
  import { skinStyle } from "../ui/skins";
  import { transcripts } from "../state/transcripts.svelte";
  import { untrack } from "svelte";
  import { getCurrentWebview } from "@tauri-apps/api/webview";
  import { api, roomInfo, isVoice, mediaUrlOf, msgType, pollOf, timeline, type Caps, type Message } from "../engine/models";
  import { mediaSrc, networkName } from "../engine/networks";
  import { inTauri, onChange, parse, saveMedia, shell } from "../engine/transport";
  import { clock, dayLabel, t } from "../i18n";
  import { app } from "../state/app.svelte";
  import { toast } from "../state/toast.svelte";
  import { previewOf } from "../util/preview";
  import Avatar from "../ui/Avatar.svelte";
  import Spinner from "../ui/Spinner.svelte";
  import { openMenu, type MenuItem } from "../ui/menu.svelte";
  import Bubble from "./chat/Bubble.svelte";
  import Composer from "./chat/Composer.svelte";
  import ChatInfo from "./ChatInfo.svelte";
  import { unopenedSnaps, viewOnceOf } from "./chat/SnapPlayer.svelte";
  import { chatMenuItems } from "./chatMenu";
  import Phone from "phosphor-svelte/lib/Phone";
  import VideoCamera from "phosphor-svelte/lib/VideoCamera";
  import Info from "phosphor-svelte/lib/Info";
  import CaretLeft from "phosphor-svelte/lib/CaretLeft";
  import ArrowDown from "phosphor-svelte/lib/ArrowDown";
  import DownloadSimple from "phosphor-svelte/lib/DownloadSimple";
  import PushPin from "phosphor-svelte/lib/PushPin";
  import Headset from "phosphor-svelte/lib/Headset";

  let { roomId, narrow = false }: { roomId: string; narrow?: boolean } = $props();

  const QUICK = ["❤️", "👍", "😂", "😮", "😢", "🙏"];

  let room = $derived(app.selectedRoom);
  let messages = $state<Message[]>([]);
  let newSnaps = $derived(unopenedSnaps(messages));
  // Messages after this moment came in (or were sent) with the chat open: they slide in.
  const openedAt = Date.now();
  let loading = $state(true);
  let loadingOlder = $state(false);
  let atStart = $state(false);
  let replyTo = $state<Message | null>(null);
  let editing = $state<Message | null>(null);
  let caps = $state<Caps>({});
  /** Instagram: the chat's pinned messages, newest pin first. */
  let pinned = $state<string[]>([]);
  const reload = () => load();
  let scroller = $state<HTMLDivElement>();
  let composer = $state<Composer>();
  let atBottom = $state(true);
  let highlightId = $state<string | null>(null);
  let dropping = $state(false);
  let lightbox = $state<Message | null>(null);
  let presence = $state<any>({});

  let byId = $derived(new Map(messages.map((m) => [m.id, m])));
  /** The latest message sent: its ticks stay shown. */
  let lastMineId = $derived(messages.length && messages[messages.length - 1].mine ? messages[messages.length - 1].id : "");
  let typingNames = $derived((app.typing[roomId] ?? []).length);
  let canSend = $derived(caps.send_text !== false);

  async function load() {
    const latest = await timeline(roomId, 0, Math.max(60, Math.min(messages.length, 200))).catch(() => []);
    // Keep older pages already loaded, replace the newest ones.
    const oldestNew = latest[0]?.ts ?? Infinity;
    const older = messages.filter((m) => m.ts < oldestNew && !latest.some((l) => l.id === m.id));
    messages = [...older, ...latest];
    loading = false;
    remember(roomId, messages);
  }

  async function loadOlder() {
    if (loadingOlder || atStart || !messages.length) return;
    loadingOlder = true;
    const before = messages[0].ts;
    const page = await timeline(roomId, before, 50).catch(() => []);
    const fresh = page.filter((m) => !byId.has(m.id));
    if (fresh.length === 0) atStart = true;
    messages = [...fresh, ...messages];
    loadingOlder = false;
  }

  let reloadTimer: ReturnType<typeof setTimeout> | null = null;
  function scheduleReload() {
    if (reloadTimer) return;
    reloadTimer = setTimeout(() => {
      reloadTimer = null;
      load();
    }, 80);
  }

  $effect(() => {
    const id = roomId;
    // Read ahead (state/timelines): shown at once, then refreshed.
    const known = cached(id);
    loading = !known;
    messages = known ?? [];
    atStart = false;
    replyTo = null;
    editing = null;
    untrack(() => {
      load().then(() => {
        if (app.focusEvent) jump(app.focusEvent);
      });
    });
    api.setViewing(id).catch(() => {});
    api.presence(id).then((p) => (presence = JSON.parse(p || "{}"))).catch(() => {});
    const off = onChange((c) => {
      if (c.room_id !== id) return;
      if (["event", "event_update", "reaction", "message_status", "receipt", "hidden", "starred", "transcript"].includes(c.kind)) {
        scheduleReload();
        if (c.kind === "event" && atBottom && app.windowFocused) markRead();
      }
      if (c.kind === "presence") api.presence(id).then((p) => (presence = JSON.parse(p || "{}"))).catch(() => {});
    });
    return () => {
      off();
      api.setViewing("").catch(() => {});
    };
  });

  // What this chat offers (room_info's caps): anything the engine doesn't do there is hidden.
  $effect(() => {
    const id = roomId;
    caps = {};
    roomInfo(id)
      .then((i) => {
        if (id === roomId) caps = i.caps;
      })
      .catch(() => {});
  });
  $effect(() => {
    const id = roomId;
    pinned = [];
    if (room?.network === "instagram" || room?.network === "whatsapp") api.instagramPinned(id).then((x) => (pinned = parse<string[]>(x, []))).catch(() => {});
  });
  // Instagram: the chat in the colours of its theme on the network (bubbles, background).
  let themeJson = $state("");
  $effect(() => {
    const id = roomId;
    themeJson = "";
    if (room?.network !== "instagram") return;
    const read = () => api.chatTheme(id).then((x) => (themeJson = x || "")).catch(() => {});
    read();
    return onChange((c) => {
      if (c.kind === "theme" && c.room_id === id) read();
    });
  });
  /** "#RRGGBB" or Android's "AARRGGBB", as Instagram writes colours. */
  function cssColor(s: string): string {
    const h = (s ?? "").replace(/^#|^0x/i, "");
    if (/^[0-9a-f]{6}$/i.test(h)) return "#" + h;
    if (/^[0-9a-f]{8}$/i.test(h)) return "#" + h.slice(2) + h.slice(0, 2);
    return "";
  }
  let themeStyle = $derived.by(() => {
    const o = parse<any>(themeJson, null)?.[app.dark ? "dark" : "light"];
    if (!o) return "";
    const mine = ((o.bubble ?? []) as string[]).map(cssColor).filter(Boolean);
    const v: string[] = [];
    if (mine.length) v.push(`--bubble-out: ${mine.length > 1 ? `linear-gradient(180deg, ${mine.join(", ")})` : mine[0]}`);
    if (cssColor(o.bubbleText)) v.push(`--bubble-out-text: ${cssColor(o.bubbleText)}`);
    if (cssColor(o.theirs)) v.push(`--bubble-in: ${cssColor(o.theirs)}`);
    if (cssColor(o.theirsText)) v.push(`--bubble-in-text: ${cssColor(o.theirsText)}`);
    if (o.image) v.push(`--chat-bg: url("${mediaSrc(o.image)}") center / cover no-repeat`);
    else if (cssColor(o.color)) v.push(`--chat-bg: ${cssColor(o.color)}`);
    return v.join("; ");
  });
  // The network's look (its bubbles, its wallpaper), under the chat's own theme (Instagram's).
  let chatStyle = $derived([app.prefs.mosaikEverywhere ? "" : skinStyle(room?.network ?? "", app.dark), themeStyle].filter(Boolean).join("; "));
  /** Snapchat's notices (a screenshot, a call): one sentence about who did it, not a bubble. */
  const SNAP_NOTICES: Record<string, [string, string]> = {
    "Took a screenshot of chat!": ["You took a screenshot of Chat!", "%1 took a screenshot of Chat!"],
    "Took a screenshot of a Snap!": ["You took a screenshot of a Snap!", "%1 took a screenshot of a Snap!"],
    "Screen recorded chat!": ["You screen recorded Chat!", "%1 screen recorded Chat!"],
    "Screen recorded a Snap!": ["You screen recorded a Snap!", "%1 screen recorded a Snap!"],
    "Saved to camera roll": ["You saved to Camera Roll!", "%1 saved to Camera Roll!"],
    "Missed video call": ["", ""],
    "Missed voice call": ["", ""],
    "Video call ended": ["", ""],
    "Voice call ended": ["", ""],
    "Started a video call": ["", ""],
    "Started a voice call": ["", ""],
    "Updated group members": ["", ""],
    "Renamed the group": ["", ""],
    "Deleted a message": ["", ""],
    "Created the group": ["", ""],
  };
  function snapNotice(m: Message): string {
    const body = m.content?.body ?? "";
    const [mine, theirs] = SNAP_NOTICES[body];
    const name = m.sender_name || t("Someone");
    if (mine) return m.mine ? t(mine) : t(theirs, name);
    return (m.mine ? t("You") : name) + " · " + t(body);
  }
  let pinnedMsg = $derived(pinned.length ? (byId.get(pinned[0]) ?? null) : null);

  // Read when opened (unless the user hid read receipts: the engine knows).
  let readSent = false;
  function markRead() {
    if (!room) return;
    // A message request: read here only (its sender isn't told).
    if (room.request) api.markReadHere(roomId).catch(() => {});
    else api.markRead(roomId, "").catch(() => {});
  }
  $effect(() => {
    if (room && !readSent && (room.unread > 0 || room.marked_unread)) {
      readSent = true;
      if (room.marked_unread) api.setMarkedUnread(roomId, false).catch(() => {});
      markRead();
    }
  });

  // Read once a frame at most: reading the heights mid-scroll makes WebKit lay out again.
  let scrollQueued = false;
  function onscroll() {
    if (scrollQueued) return;
    scrollQueued = true;
    requestAnimationFrame(() => {
      scrollQueued = false;
      if (!scroller) return;
      // column-reverse: scrollTop is 0 at the bottom and negative going up.
      atBottom = scroller.scrollTop > -80;
      const toTop = scroller.scrollHeight - scroller.clientHeight + scroller.scrollTop;
      if (toTop < 400) loadOlder();
    });
  }

  function toBottom() {
    scroller?.scrollTo({ top: 0, behavior: "smooth" });
  }

  async function jump(id: string) {
    app.focusEvent = null;
    for (let i = 0; i < 20 && !byId.has(id) && !atStart; i++) await loadOlder();
    const el = document.getElementById("m-" + id);
    if (el) {
      el.scrollIntoView({ block: "center", behavior: "smooth" });
      highlightId = id;
      setTimeout(() => (highlightId = null), 1800);
    }
  }

  // Messages grouped as Messages does: same sender within 3 minutes, day separators.
  let rows = $derived.by(() => {
    const out: any[] = [];
    let prev: Message | null = null;
    messages.forEach((m, i) => {
      const next = messages[i + 1];
      const newDay = !prev || new Date(prev.ts).toDateString() !== new Date(m.ts).toDateString();
      // As Messages: the day and time above a message after an hour's silence.
      if (newDay || m.ts - prev!.ts > 3_600_000) out.push({ kind: "day", label: `${dayLabel(m.ts)} ${clock(m.ts)}`, key: "d" + m.ts });
      const first = newDay || !prev || prev.sender !== m.sender || m.ts - prev.ts > 180_000;
      const last = !next || next.sender !== m.sender || next.ts - m.ts > 180_000 || new Date(next.ts).toDateString() !== new Date(m.ts).toDateString();
      out.push({ kind: "msg", msg: m, first, last, key: m.id });
      prev = m;
    });
    return out.reverse(); // column-reverse
  });

  function react(m: Message, key: string) {
    const mine = m.reactions.find((r) => r.key === key && r.mine);
    app.run<unknown>(() => (room?.network !== "discord" && mine ? api.redact(roomId, mine.my_event) : api.react(roomId, m.id, key)));
  }

  function messageMenu(m: Message, e: MouseEvent) {
    const net = room?.network ?? "";
    const snapchat = net === "snapchat";
    const live = !m.redacted;
    const type = msgType(m);
    const stickerPack = !!m.content?.["com.omnichat.sticker_pack"];
    const items: MenuItem[] = [];
    if (live && caps.react) items.push({ label: "", emojis: { list: QUICK, pick: (k) => react(m, k) } });
    if (caps.reply && caps.send_text !== false) items.push({ label: t("Reply"), action: () => (replyTo = m) });
    const body = m.content?.body ?? "";
    if (live && isVoice(m) && !transcripts.texts[m.id]) items.push({ label: t("Transcribe"), action: () => transcripts.request(roomId, m) });
    if (transcripts.texts[m.id]) items.push({ label: t("Copy the transcript"), action: () => navigator.clipboard.writeText(transcripts.texts[m.id]).then(() => toast(t("Copied"))) });
    if (live && body && ["m.text", "m.notice", "m.emote"].includes(type)) items.push({ label: t("Copy text"), action: () => navigator.clipboard.writeText(body).then(() => toast(t("Copied"))) });
    if (caps.edit && m.mine && live && type === "m.text" && !stickerPack) items.push({ label: t("Edit"), action: () => (editing = m) });
    // A photo's, video's or file's caption, where the network lets it be changed.
    if (m.mine && live && caps?.edit_caption && ["m.image", "m.video", "m.file"].includes(type) && !viewOnceOf(m)) items.push({ label: t("Edit caption"), action: () => (editing = m) });
    // A sticker pack sent on WhatsApp, a Telegram sticker's set: kept whole.
    if (live && stickerPack)
      items.push({
        label: t("Add the sticker pack"),
        action: () => {
          toast(t("Getting the sticker pack…"));
          app.run(() => api.importStickerPack(roomId, m.id), t("Sticker pack added to your stickers"));
        },
      });
    if (live && !pollOf(m) && (!snapchat || !viewOnceOf(m))) items.push({ label: t("Forward"), action: () => (app.modal = { name: "forward", arg: { eventId: m.id } }) });
    const url = mediaUrlOf(m);
    if (url && live && !viewOnceOf(m)) {
      items.push({ label: t("Open"), action: () => openMedia(url) });
      items.push({ label: t("Save as…"), action: () => save(url, m.content.filename || m.content.body || "file") });
    }
    if (snapchat && live) {
      const saved = !!m.content?.["com.omnichat.snap"]?.saved_me;
      items.push({ label: saved ? t("Unsave from chat") : t("Save in chat"), action: () => app.run(() => api.snapSaveMessage(roomId, m.id, !saved)).then(reload) });
    }
    if ((net === "instagram" || net === "whatsapp") && caps.pin && live) {
      const isPinned = pinned.includes(m.id);
      items.push({
        label: isPinned ? t("Unpin") : t("Pin"),
        action: () =>
          app.run(() => api.instagramPinMessage(roomId, m.id, !isPinned)).then((r) => {
            if (r !== undefined) pinned = isPinned ? pinned.filter((x) => x !== m.id) : [m.id, ...pinned];
          }),
      });
    }
    if (live) items.push({ label: m.starred ? t("Unstar") : t("Star"), action: () => app.run(() => api.setStarred(roomId, m.id, !m.starred)) });
    if (live) items.push({ label: t("Remind me"), action: () => (app.modal = { name: "remind", arg: { roomId, roomName: room?.name ?? "", msg: m } }) });
    if (m.mine && m.status === "failed") items.push({ label: t("Resend"), action: () => app.run(() => api.resend(m.id)) });
    items.push({ label: t("Info"), action: () => (app.modal = { name: "message-info", arg: { roomId, msg: m } }) });
    items.push({ separator: true, label: "" });
    if (m.mine && live && caps.unsend) items.push({ label: net === "instagram" ? t("Unsend") : t("Delete for everyone"), danger: true, action: () => app.run(() => api.redact(roomId, m.id)) });
    items.push({ label: t("Delete for me"), danger: true, action: () => app.run(() => api.hideMessage(roomId, m.id)) });
    openMenu(e, items);
  }

  /** A message's file with the computer's app for it; a program is shown in its folder instead. */
  async function openMedia(url: string) {
    const opened = await app.run(() => shell<boolean>("media_open", { uri: url }));
    if (opened === false) toast(t("This file could run a program, so it is shown in its folder instead."));
  }

  async function save(url: string, name: string) {
    const saved = await app.run(() => saveMedia(url, name));
    if (saved) toast(t("Saved"));
  }

  function reactPicker(m: Message, e: MouseEvent) {
    openMenu(e, [{ label: "", emojis: { list: QUICK, pick: (k) => react(m, k) } }]);
  }

  // ArrowUp in an empty composer: edit the last message sent.
  $effect(() => {
    const f = () => {
      if (!caps.edit) return;
      const last = [...messages].reverse().find((m) => m.mine && msgType(m) === "m.text" && !m.redacted);
      if (last) editing = last;
    };
    window.addEventListener("mosaik-edit-last", f);
    return () => window.removeEventListener("mosaik-edit-last", f);
  });

  // Files dropped on the window are sent to this chat.
  $effect(() => {
    if (!inTauri) return;
    const un = getCurrentWebview().onDragDropEvent((e) => {
      if (e.payload.type === "over" || e.payload.type === "enter") dropping = true;
      else if (e.payload.type === "leave") dropping = false;
      else if (e.payload.type === "drop") {
        dropping = false;
        if (e.payload.paths.length) composer?.sendFiles(e.payload.paths);
      }
    });
    return () => {
      un.then((f) => f());
    };
  });

  async function call(video: boolean) {
    const id = await app.run(() => (video ? api.startVideoCall(roomId) : api.startCall(roomId)));
    if (id) app.call = { id, network: room?.network ?? "", state: "ringing", name: room?.name ?? "", video, outgoing: true, reason: "", emojis: "", audio: true, camera: video, peerVideo: video };
  }

  let subtitle = $derived.by(() => {
    if (!room) return "";
    if (typingNames) return t("typing…");
    if (room.server) return room.server;
    if (presence?.online || room.online) return t("online");
    if (app.multiAccount(room.network)) return `${networkName(room.network)} · ${app.accountName(room.network, room.login_id)}`;
    return networkName(room.network);
  });
</script>

<div class="conv" class:info-open={app.infoOpen && !!room}>
  <div class="main" class:themed={chatStyle.includes("--chat-bg")} style={chatStyle}>
    <div class="head-fade"></div>
    <header class="head" class:side={app.infoOpen && !narrow} data-tauri-drag-region>
      {#if narrow}
        <button class="circle glass back" aria-label={t("Back")} onclick={() => (app.selected = null)}><CaretLeft size={18} /></button>
      {/if}
      <div class="who-wrap" data-tauri-drag-region>
        <button class="who glass" onclick={() => (app.infoOpen = !app.infoOpen)} oncontextmenu={(e) => room && openMenu(e, chatMenuItems(room))}>
          {#if room}<Avatar name={room.name} src={room.avatar} size={40} network={room.network} />{/if}
          <span class="name-cap">
            <span class="ellipsis nm">{room?.server ? "#" + (room.channel || room.name) : (room?.name ?? "")}</span>
            <span class="sub ellipsis" class:typing={typingNames > 0}>{subtitle}</span>
          </span>
        </button>
      </div>
      <div class="head-actions glass">
        {#if room && caps.call}
          <button class="circle glass" aria-label={t("Call")} title={t("Call")} onclick={() => call(false)}><Phone size={17} /></button>
          {#if caps.video_call}
            <button class="circle glass" aria-label={t("Video call")} title={t("Video call")} onclick={() => call(true)}><VideoCamera size={17} /></button>
          {/if}
        {/if}
        {#if room?.network === "discord" && room.server}
          <button class="circle glass" aria-label={t("Voice channels")} title={t("Voice channels")} onclick={() => room && (app.modal = { name: "dc-voice", arg: { roomId: room.id } })}><Headset size={17} /></button>
        {/if}
        <button class="circle glass" class:on={app.infoOpen} aria-label={t("Info")} title={t("Info")} onclick={() => (app.infoOpen = !app.infoOpen)}><Info size={17} /></button>
      </div>
    </header>

    {#if pinned.length}
      <button class="pin-bar glass" onclick={() => jump(pinned[0])}>
        <PushPin size={14} weight="fill" />
        <span class="ellipsis">{pinnedMsg ? previewOf(pinnedMsg) : t("Pinned message")}</span>
        {#if pinned.length > 1}<span class="dim">+{pinned.length - 1}</span>{/if}
      </button>
    {/if}
    {#if room?.network === "snapchat" && newSnaps.length}
      <div class="snap-banner">
        <span class="snap-mark"></span>
        <span class="grow">{newSnaps.length > 1 ? t("%1 new Snaps", newSnaps.length) : t("New Snap")}</span>
        <button class="btn sm link" onclick={() => room && app.run(() => api.snapViewAll(room.id))}>{t("Mark all as viewed")}</button>
        <button class="btn sm view" onclick={() => room && (app.snapPlayer = { roomId: room.id, name: room.name, avatar: room.avatar, snaps: newSnaps, chat: false })}>{t("View")}</button>
      </div>
    {/if}

    <div class="scroller" bind:this={scroller} {onscroll}>
      {#if typingNames}
        <div class="typing-row"><span class="typing-bubble"><i></i><i></i><i></i></span></div>
      {/if}
      {#each rows as r (r.key)}
        {#if r.kind === "day"}
          <div class="day">{r.label}</div>
        {:else if room?.network === "snapchat" && msgType(r.msg) === "m.notice" && !r.msg.redacted && SNAP_NOTICES[r.msg.content?.body ?? ""]}
          <div class="day snap-notice">{snapNotice(r.msg)} · {clock(r.msg.ts)}</div>
        {:else}
          <Bubble
            msg={r.msg}
            {roomId}
            network={room?.network ?? ""}
            first={r.first}
            last={r.last}
            showName={!room?.is_dm}
            showAvatar={!room?.is_dm && r.last}
            replied={byId.get(r.msg.content?.["m.relates_to"]?.["m.in_reply_to"]?.event_id ?? "")}
            highlight={highlightId === r.msg.id}
            fresh={r.msg.ts > openedAt}
            keepMeta={r.msg.id === lastMineId}
            onreact={caps.react ? reactPicker : undefined}
            onreply={caps.reply && caps.send_text !== false
              ? (m) => {
                  replyTo = m;
                  composer?.focus();
                }
              : undefined}
            onmenu={messageMenu}
            onopen={(m) => (lightbox = m)}
            onjump={jump}
            onreactionclick={react}
          />
        {/if}
      {/each}
      {#if loading || loadingOlder}
        <div class="loading"><Spinner /></div>
      {:else if atStart || room?.history_start}
        <div class="start dim">{t("Beginning of the conversation")}</div>
      {/if}
      <div class="top-pad"></div>
    </div>

    {#if !atBottom}
      <button class="to-bottom glass" aria-label={t("Latest messages")} onclick={toBottom}><ArrowDown size={16} /></button>
    {/if}

    {#if room?.request}
      <div class="request glass">
        <span>{t("Message requests")}</span>
        <button class="btn primary" onclick={() => app.run(() => api.acceptRequest(roomId))}>{t("Accept")}</button>
      </div>
    {/if}

    <Composer bind:this={composer} {roomId} network={room?.network ?? ""} {room} {caps} bind:replyTo bind:editing {canSend} onsent={toBottom} />

    {#if dropping}
      <div class="drop"><span>{t("Drop files to send them")}</span></div>
    {/if}
  </div>

  {#if app.infoOpen && room}
    <ChatInfo {room} onclose={() => (app.infoOpen = false)} />
  {/if}
</div>

{#if lightbox}
  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
  <div class="lightbox" onclick={() => (lightbox = null)}>
    <img src={mediaSrc(mediaUrlOf(lightbox))} alt={previewOf(lightbox)} />
    <div class="lb-actions">
      <button
        class="circle glass"
        aria-label={t("Save as…")}
        onclick={async (e) => {
          e.stopPropagation();
          const m = lightbox!;
          save(mediaUrlOf(m), m.content.filename || m.content.body || "photo.jpg");
        }}><DownloadSimple size={18} /></button
      >
    </div>
  </div>
{/if}

<svelte:window onkeydown={(e) => e.key === "Escape" && lightbox && (lightbox = null)} />

<style>
  .conv {
    flex: 1;
    display: flex;
    min-height: 0;
    position: relative;
  }
  .main {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    position: relative;
  }
  /* A mid-sized window: the info panel goes over the chat (ChatInfo), and over this header too;
     the window's buttons stay above both. */
  @media (max-width: 1100px) {
    .conv.info-open .head {
      z-index: 14;
    }
  }
  /* Another chat opened: its messages come in softly. */
  .scroller {
    animation: chat-in 0.28s var(--ease-out);
  }
  @keyframes chat-in {
    from {
      opacity: 0;
      transform: translateY(6px);
    }
  }
  .head {
    position: absolute;
    top: 0;
    left: 0;
    right: 0;
    /* Over the window's drag strip (App's topbar): its buttons stay clickable. */
    z-index: 25;
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 10px 104px 0 14px;
    pointer-events: none;
  }
  /* Under the window controls, which the header (above them) leaves visible. */
  .head-fade {
    position: absolute;
    top: 0;
    left: 0;
    right: 0;
    height: 88px;
    z-index: 10;
    pointer-events: none;
    /* The window's own backdrop, so the strip under the controls doesn't show as a band. */
    background: var(--backdrop, var(--window));
    background-attachment: fixed;
    -webkit-mask-image: linear-gradient(to bottom, #000 20%, transparent);
    mask-image: linear-gradient(to bottom, #000 20%, transparent);
  }
  .head > * {
    pointer-events: auto;
  }
  .who-wrap {
    flex: 1;
    display: flex;
    min-width: 0;
  }
  .who, .head-actions {
    display: flex;
    align-items: center;
    background: var(--glass-strong);
    border-radius: 999px;
    /* Keep scrolling cheap in WebKitGTK. */
    backdrop-filter: none;
    -webkit-backdrop-filter: none;
  }
  .who {
    gap: 10px;
    padding: 4px 18px 4px 4px;
    max-width: 100%;
    min-width: 0;
    text-align: start;
  }
  .name-cap {
    display: flex;
    flex-direction: column;
    gap: 2px;
    max-width: 340px;
    min-width: 0;
  }
  .nm {
    font-weight: 650;
    font-size: 15px;
    letter-spacing: -0.02em;
    max-width: 100%;
  }
  .sub {
    font-size: 12px;
    color: var(--text-2);
    max-width: 100%;
  }
  .sub.typing {
    color: var(--blue);
  }
  .head-actions {
    flex: none;
    padding: 3px;
    gap: 2px;
  }
  .head-actions .circle {
    background: transparent;
    box-shadow: none;
    border: none;
  }
  .head-actions .circle:hover, .head-actions .circle.on {
    background: var(--fill);
  }
  .head.side {
    padding-right: 14px;
  }
  @media (max-width: 560px) {
    .head {
      padding: 36px 8px 0;
      gap: 5px;
    }
    .who {
      gap: 6px;
      padding-inline-end: 10px;
    }
    .top-pad {
      min-height: 98px;
    }
  }
  .circle {
    width: 34px;
    height: 34px;
    border-radius: 50%;
    display: flex;
    align-items: center;
    justify-content: center;
    background: var(--glass-strong);
    color: var(--text-2);
  }
  .circle:hover,
  .circle.on {
    color: var(--blue);
  }
  .scroller {
    flex: 1;
    /* The scrollbar's room kept from the start: lines don't wrap again once the chat scrolls. */
    overflow-y: scroll;
    display: flex;
    flex-direction: column-reverse;
    padding-bottom: 8px;
    /* Pictures size from the chat's width (MediaView's cqi). */
    container-type: inline-size;
  }
  .top-pad {
    height: 86px;
    flex: none;
  }
  .day {
    align-self: center;
    font-size: 11px;
    font-weight: 500;
    color: var(--text-2);
    margin: 20px 0 8px;
    flex: none;
    padding: 5px 12px;
    background: var(--glass-strong);
    border: 1px solid var(--glass-border);
    border-radius: 999px;
    font-variant-numeric: tabular-nums;
  }
  .day::first-letter {
    text-transform: uppercase;
  }
  .loading,
  .start {
    align-self: center;
    padding: 14px;
    font-size: 12px;
  }
  .main.themed {
    background: var(--chat-bg);
    border-radius: var(--r-panel);
  }
  .snap-notice {
    font-style: normal;
  }
  .pin-bar {
    position: absolute;
    top: 64px;
    left: 50%;
    transform: translateX(-50%);
    z-index: 12;
    display: flex;
    align-items: center;
    gap: 8px;
    max-width: 60%;
    padding: 6px 14px;
    border-radius: 999px;
    font-size: 12.5px;
    color: var(--text);
  }
  /* Under the chat's name (not over it), solid so it reads on any wallpaper. */
  .snap-banner {
    position: absolute;
    top: 104px;
    left: 50%;
    transform: translateX(-50%);
    z-index: 12;
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 6px 6px 6px 14px;
    border-radius: 999px;
    font-size: 13px;
    font-weight: 600;
    white-space: nowrap;
    color: var(--text);
    background: var(--glass-strong);
    backdrop-filter: blur(20px);
    -webkit-backdrop-filter: blur(20px);
    border: 0.5px solid var(--glass-border);
    box-shadow: var(--shadow-soft);
    animation: banner-in 0.28s cubic-bezier(0.2, 0.8, 0.2, 1);
  }
  @keyframes banner-in {
    from {
      opacity: 0;
      transform: translate(-50%, -6px);
    }
  }
  .snap-banner .link {
    background: none;
    color: var(--text-2);
  }
  .snap-banner .link:hover {
    color: var(--text);
    background: var(--fill);
  }
  .snap-banner .view {
    background: #f23c57;
    color: #fff;
    padding-inline: 16px;
  }
  .snap-banner .view:hover {
    background: color-mix(in srgb, #f23c57 88%, #000);
  }
  .snap-mark {
    width: 12px;
    height: 12px;
    border-radius: 3px;
    background: #f23c57;
    flex: none;
  }
  .btn.sm {
    padding: 4px 12px;
    font-size: 12px;
  }
  .typing-row {
    padding: 6px 16px 2px 52px;
  }
  .typing-bubble {
    display: inline-flex;
    gap: 4px;
    padding: 11px 14px;
    border-radius: 18px;
    background: var(--bubble-in);
  }
  .typing-bubble i {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--text-2);
    animation: bounce 1.2s infinite;
  }
  .typing-bubble i:nth-child(2) {
    animation-delay: 0.15s;
  }
  .typing-bubble i:nth-child(3) {
    animation-delay: 0.3s;
  }
  @keyframes bounce {
    0%,
    60%,
    100% {
      opacity: 0.35;
      transform: none;
    }
    30% {
      opacity: 1;
      transform: translateY(-3px);
    }
  }
  .to-bottom {
    position: absolute;
    right: 20px;
    bottom: 70px;
    width: 34px;
    height: 34px;
    border-radius: 50%;
    display: flex;
    align-items: center;
    justify-content: center;
    background: var(--glass-strong);
    z-index: 5;
  }
  .request {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    margin: 0 14px 8px;
    padding: 8px 10px 8px 16px;
    border-radius: 14px;
  }
  .drop {
    position: absolute;
    inset: 8px;
    border-radius: 18px;
    border: 2px dashed var(--blue);
    background: color-mix(in srgb, var(--blue) 10%, transparent);
    display: flex;
    align-items: center;
    justify-content: center;
    font-weight: 600;
    color: var(--blue);
    z-index: 30;
    pointer-events: none;
  }
  .lightbox {
    border-radius: var(--r-frame, 0);
    overflow: hidden;
    position: fixed;
    inset: 0;
    z-index: 90;
    background: rgba(0, 0, 0, 0.86);
    display: flex;
    align-items: center;
    justify-content: center;
    animation: fade-in 0.15s;
  }
  .lightbox img {
    max-width: 92vw;
    max-height: 90vh;
    object-fit: contain;
    border-radius: 6px;
  }
  .lb-actions {
    position: absolute;
    top: 14px;
    right: 120px;
  }
</style>
