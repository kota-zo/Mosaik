<script lang="ts">
  import { prefetch } from "../state/timelines";
  import { hasUnread, type Room } from "../engine/models";
  import { shortTime, t } from "../i18n";
  import { noticeSentence, saidText } from "../util/said";
  import { app } from "../state/app.svelte";
  import Avatar from "../ui/Avatar.svelte";
  import { openMenu } from "../ui/menu.svelte";
  import { chatMenuItems } from "./chatMenu";
  import BellSlash from "phosphor-svelte/lib/BellSlash";
  import Ghost from "phosphor-svelte/lib/Ghost";
  import Checks from "phosphor-svelte/lib/Checks";
  import WarningCircle from "phosphor-svelte/lib/WarningCircle";

  let { room }: { room: Room } = $props();
  let selected = $derived(app.view === "chats" && app.selected === room.id);
  let unread = $derived(hasUnread(room));
  let typing = $derived((app.typing[room.id] ?? []).length > 0);
  let title = $derived(room.server ? `${room.channel || room.name}` : room.name || "…");
  // Snapchat: its own status line ("New Snap", "Opened"…) with its red, blue or purple mark.
  const NOTICES = new Set(["Took a screenshot of chat!", "Took a screenshot of a Snap!", "Screen recorded chat!", "Screen recorded a Snap!", "Saved to camera roll", "Missed video call", "Missed voice call", "Video call ended", "Voice call ended", "Started a video call", "Started a voice call", "Updated group members", "Renamed the group", "Deleted a message", "Created the group"]);
  const RED = "#f23c57";
  const BLUE = "#0fadff";
  const PURPLE = "#9b55a0";
  // A pointer resting on the row reads the chat ahead: it opens at once.
  let hover: ReturnType<typeof setTimeout> | undefined;
  let snap = $derived.by(() => {
    if (room.network !== "snapchat") return null;
    const r = room;
    const chats = r.marked_unread && r.chats_new === 0 && r.snaps_new === 0 ? 1 : r.chats_new;
    const snapColor = r.snap_audio ? PURPLE : RED;
    const isSnap = /^snap$/i.test(r.preview) || r.preview.startsWith("📷") || r.preview.startsWith("🎥");
    const incoming = isSnap ? RED : BLUE;
    const s = (mark: "square" | "arrow" | null, filled: boolean, color: string, label: string, strong: boolean) => ({ mark, filled, color, label, strong });
    if (r.preview_mine && r.preview_status === "failed") return s("arrow", false, RED, t("Failed to send"), true);
    if (r.preview_mine && r.preview_status === "pending") return s("arrow", false, "", t("Sending…"), false);
    if (r.snaps_new > 0 && chats > 0) return s("square", true, snapColor, t("New Snaps and Chats"), true);
    if (r.snaps_new > 1) return s("square", true, snapColor, t("%1 new Snaps", r.snaps_new), true);
    if (r.snaps_new > 0) return s("square", true, snapColor, t("New Snap"), true);
    if (r.snaps_phone > 0) return s("square", true, RED, t("New Snap on your phone"), true);
    if (chats > 9) return s("square", true, BLUE, t("9+ new Chats"), true);
    if (chats > 1) return s("square", true, BLUE, t("%1 new Chats", chats), true);
    if (chats > 0) return s("square", true, BLUE, t("New Chat"), true);
    if (NOTICES.has(r.preview)) return s(null, false, "", (r.preview_mine ? t("You") : r.preview_from || r.name) + " · " + t(r.preview), false);
    if (r.preview_mine && r.preview_read) return s("arrow", false, incoming, t("Opened"), false);
    if (r.preview_mine) return s("arrow", true, incoming, t("Delivered"), false);
    if (r.preview) return s("square", false, incoming, t("Received"), false);
    return s(null, false, "", t("Click to chat"), false);
  });
  let preview = $derived.by(() => {
    if (typing) return t("typing…");
    // A group's system line: one sentence naming who did it.
    if (room.preview_notice) return noticeSentence(room.preview_notice, room.preview_mine, room.preview_from || (room.is_dm ? room.name : "") || t("Someone"));
    // The engine's words ("📷 Photo", a notice) in the app's language; the person's own as they are.
    let p = saidText(room.preview_i18n) ?? room.preview;
    if (room.preview_mine && p) p = t("You: ") + p;
    else if (!room.is_dm && room.preview_from && !p.startsWith(room.preview_from)) p = `${room.preview_from}: ${p}`;
    return p;
  });
</script>

<button
  class="row"
  class:selected
  class:unread
  onclick={() => app.open(room.id)}
  oncontextmenu={(e) => openMenu(e, chatMenuItems(room))}
  onmouseenter={() => (hover = setTimeout(() => prefetch(room.id, true), 70))}
  onmouseleave={() => clearTimeout(hover)}
>
  <span class="dot" class:on={unread && !selected}></span>
  <Avatar name={room.name} src={room.avatar} size={44} network={room.network} online={room.online} />
  <div class="text">
    <div class="line1">
      <span class="name ellipsis">{#if room.server}<span class="hash">#</span>{/if}{title}</span>
      {#if room.ghost}<Ghost size={12} />{/if}
      {#if room.muted}<BellSlash size={12} />{/if}
      <span class="time">{shortTime(room.last_ts)}</span>
    </div>
    <div class="line2">
      {#if room.preview_mine && room.preview_status === "failed"}
        <WarningCircle size={13} color="var(--red)" />
      {:else if room.preview_mine && room.preview_read}
        <Checks size={13} />
      {/if}
      {#if snap && !typing}
        {#if snap.mark}
          <!-- Snapchat's marks: a square (received), an arrow (sent); full when new/delivered. -->
          <svg class="smark" viewBox="0 0 12 12" style:--c={snap.color || "var(--text-3)"} aria-hidden="true">
            {#if snap.mark === "square"}
              <rect x="1.25" y="1.25" width="9.5" height="9.5" rx="2" fill={snap.filled ? "var(--c)" : "none"} stroke="var(--c)" stroke-width="2" />
            {:else}
              <path d="M2 1.6 L10.6 6 L2 10.4 Z" fill={snap.filled ? "var(--c)" : "none"} stroke="var(--c)" stroke-width="1.8" stroke-linejoin="round" />
            {/if}
          </svg>
        {/if}
        <span class="preview" class:strong={snap.strong} style:color={snap.strong ? snap.color : undefined}>{snap.label}</span>
      {:else}
        <span class="preview" class:typing>{preview}</span>
      {/if}
      {#if room.mention_unread > 0}
        <span class="count mention">@</span>
      {:else if unread && room.unread > 1 && !room.muted}
        <span class="count">{room.unread > 99 ? "99+" : room.unread}</span>
      {/if}
    </div>
    {#if room.server && !app.filter.startsWith("discord")}
      <div class="server ellipsis">{room.server}</div>
    {:else if app.multiAccount(room.network) && room.login_id}
      <div class="server ellipsis">{app.accountName(room.network, room.login_id)}</div>
    {/if}
  </div>
</button>

<style>
  .smark {
    flex: none;
    width: 12px;
    height: 12px;
    /* Centred on the preview's first line (12.5px × 1.3). */
    margin-top: calc((1.3em - 12px) / 2);
    overflow: visible;
  }
  .preview.strong {
    font-weight: 600;
  }
  .row {
    display: flex;
    align-items: center;
    gap: 10px;
    width: 100%;
    padding: 8px 10px 8px 4px;
    border-radius: 12px;
    text-align: left;
    position: relative;
    --badge-ring: var(--sidebar-solid);
    /* Rows out of sight skip layout and paint (long lists scroll smoothly). */
    content-visibility: auto;
    contain-intrinsic-size: auto 62px;
    transition: background 0.15s ease;
  }
  .row:hover {
    background: var(--hover);
  }
  .row.selected {
    background: var(--row-selected);
    --badge-ring: var(--sidebar-solid);
  }
  .dot {
    width: 9px;
    height: 9px;
    border-radius: 50%;
    flex: none;
  }
  .dot.on {
    background: var(--blue);
  }
  .text {
    flex: 1;
    min-width: 0;
  }
  .line1 {
    display: flex;
    align-items: center;
    gap: 5px;
    color: var(--text-2);
  }
  .name {
    font-weight: 600;
    font-size: 13.5px;
    color: var(--text);
    flex: 1;
    min-width: 0;
  }
  .hash {
    opacity: 0.55;
    margin-right: 1px;
  }
  .time {
    font-size: 12px;
    flex: none;
  }
  .line2 {
    display: flex;
    align-items: flex-start;
    gap: 4px;
    color: var(--text-2);
    font-size: 12.5px;
    margin-top: 1px;
  }
  .preview {
    flex: 1;
    min-width: 0;
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
    line-height: 1.3;
    word-break: break-word;
  }
  .unread .preview {
    color: var(--text);
  }
  .preview.typing {
    color: var(--blue);
    font-style: italic;
  }
  .count {
    flex: none;
    min-width: 18px;
    height: 18px;
    padding: 0 5px;
    border-radius: 9px;
    background: var(--blue);
    color: #fff;
    font-size: 11px;
    font-weight: 600;
    display: inline-flex;
    align-items: center;
    justify-content: center;
  }
  .count.mention {
    background: var(--red);
  }
  .server {
    font-size: 11px;
    color: var(--text-3);
    margin-top: 1px;
  }
</style>
