<script lang="ts">
  import Select from "../ui/Select.svelte";
  import { pro, STATUSES, statusName, type Card } from "../state/pro.svelte";
  import { untrack } from "svelte";
  import { api, messageOf, roomInfo, search as searchMessages, type Message, type Room, type RoomInfo, type SearchHit } from "../engine/models";
  import { openMenu } from "../ui/menu.svelte";
  import { mediaSrc, networkName } from "../engine/networks";
  import { onChange, parse, pickFile, shell } from "../engine/transport";
  import { clock, shortTime, t, tk } from "../i18n";
  import { activity } from "../state/activity.svelte";
  import { app } from "../state/app.svelte";
  import { previewOf } from "../util/preview";
  import Avatar from "../ui/Avatar.svelte";
  import Segmented from "../ui/Segmented.svelte";
  import Switch from "../ui/Switch.svelte";
  import X from "phosphor-svelte/lib/X";
  import BellSlash from "phosphor-svelte/lib/BellSlash";
  import Bell from "phosphor-svelte/lib/Bell";
  import PushPin from "phosphor-svelte/lib/PushPin";
  import Archive from "phosphor-svelte/lib/Archive";
  import Export from "phosphor-svelte/lib/Export";

  let { room, onclose }: { room: Room; onclose: () => void } = $props();

  // Contact activity (Premium): this chat's timeline.
  let actAll = $state(false);
  let acts = $derived(activity.of(room.id));
  function dur(ms: number): string {
    const s = Math.max(1, Math.round(ms / 1000));
    if (s < 60) return t("%1 s", s);
    const m = Math.round(s / 60);
    return m < 60 ? t("%1 min", m) : t("%1 h %2 min", Math.floor(m / 60), m % 60);
  }
  function actText(e: { kind: string; start: number; end: number }): string {
    const secs = String(Math.max(1, Math.round((e.end - e.start) / 1000)));
    switch (e.kind) {
      case "hesitated":
        return t("Started typing, then stopped without sending (%1 s)", secs);
      case "typed":
        return t("Typed for %1 s, then sent", secs);
      case "recording_dropped":
        return t("Recorded a voice note for %1 s, then dropped it", secs);
      case "recorded":
        return t("Recorded a voice note (%1 s)", secs);
      case "online":
        return t("Online until %1 (%2)", clock(e.end), dur(e.end - e.start));
      default:
        return t("Read your messages");
    }
  }

  let card = $derived(pro.card(room.id));
  let showWork = $state(false);
  function setCard(patch: Partial<Card>) {
    pro.setCard(room.id, { ...pro.card(room.id), ...patch });
  }

  let info = $state<RoomInfo | null>(null);
  let tab = $state("media");
  let items = $state<Message[]>([]);
  let starred = $state<Message[]>([]);
  let editingName = $state(false);
  let nameDraft = $state("");
  let topicDraft = $state("");

  async function load() {
    info = await roomInfo(room.id).catch(() => null);
    nameDraft = info?.name ?? room.name;
    topicDraft = info?.topic ?? "";
  }
  $effect(() => {
    room.id;
    untrack(load);
  });
  $effect(() => {
    const k = tab;
    if (k === "starred") {
      api.starred(room.id).then((s) => (starred = parse<any[]>(s, []).map(messageOf)));
    } else {
      api.roomMedia(room.id, k, 0, 120).then((s) => (items = parse<any[]>(s, []).map(messageOf)));
    }
  });

  const DISAPPEAR = [
    { ms: 0, label: "Off" },
    { ms: 86_400_000, label: "24 h" },
    { ms: 7 * 86_400_000, label: tk("7 d") },
    { ms: 90 * 86_400_000, label: tk("90 d") },
  ];

  async function saveName() {
    editingName = false;
    if (info && nameDraft.trim() && nameDraft !== info.name) await app.run(() => api.setRoomName(room.id, nameDraft.trim()));
    if (info && topicDraft !== info.topic) await app.run(() => api.setRoomTopic(room.id, topicDraft));
    load();
  }

  async function changePhoto() {
    if (!info?.caps.avatar) return;
    const f = await pickFile({ name: "Image", extensions: ["jpg", "jpeg", "png", "webp"] });
    if (f) await app.run(() => api.setRoomAvatar(room.id, String(f)), "✓");
    load();
  }

  // Search in this chat (the engine's full-text index, this chat's hits).
  let query = $state("");

  // A chat's own settings (engine_chat.rs): each follows the general one, or Yes or No here.
  let chatSet = $state<any>(null);
  async function loadChatSet() {
    chatSet = parse<any>(await api.chatSettings(room.id).catch(() => "null"), null);
  }
  $effect(() => {
    const id = room.id;
    untrack(loadChatSet);
    return onChange((c) => {
      if (c.room_id === id && (c.kind === "chat_keeper" || c.kind === "room")) loadChatSet();
    });
  });
  const CHAT_SETTING: Record<string, string> = {
    notify: "Notifications",
    ghost_read: "Hide read receipts",
    ghost_typing: "Hide typing",
    ghost_view_once: "Open Snaps & view-once unseen",
    keep_deleted: "Keep deleted messages",
    keep_media: "Keep photos, videos & Snaps",
    snap_save: "Save in chat",
  };
  function chooseSetting(key: string, choice: string) {
    app.run(() => api.setChatSetting(room.id, key, choice)).then(loadChatSet);
  }
  let hits = $state<SearchHit[]>([]);
  let searchTimer: ReturnType<typeof setTimeout>;
  $effect(() => {
    const q = query.trim();
    clearTimeout(searchTimer);
    if (q.length < 2) {
      hits = [];
      return;
    }
    searchTimer = setTimeout(async () => (hits = (await searchMessages(q, 400).catch(() => [])).filter((h) => h.room_id === room.id).slice(0, 50)), 220);
  });

  function memberMenu(e: MouseEvent, mb: { id: string; name: string }) {
    if (!info?.caps.members) return;
    openMenu(e, [
      {
        label: t("Remove from group"),
        danger: true,
        action: () => {
          if (confirm(t("Remove %1 from the group?", mb.name || mb.id))) app.run(() => api.setMembership(room.id, mb.id, "leave")).then(load);
        },
      },
    ]);
  }

  async function exportChat() {
    const path = await app.run(() => api.exportChat(room.id));
    if (path) shell("media_open", { uri: "file:" + path }).catch(() => {});
  }
</script>

<aside class="info glass">
  <header data-tauri-drag-region>
    <button class="icon-btn" aria-label={t("Close")} onclick={onclose}><X size={15} /></button>
  </header>
  <div class="scroll">
    <div class="hero">
      <button class="photo" disabled={!info?.caps.avatar} title={info?.caps.avatar ? t("Change group photo") : ""} onclick={changePhoto}>
        <Avatar name={room.name} src={room.avatar} size={84} network={room.network} />
      </button>
      {#if editingName}
        <input class="field" bind:value={nameDraft} placeholder={t("Group name")} />
        <input class="field" bind:value={topicDraft} placeholder={t("Topic")} />
        <button class="btn primary" onclick={saveName}>{t("Save")}</button>
      {:else}
        <button class="title" disabled={!info?.caps.rename} onclick={() => (editingName = true)}>{info?.name || room.name}</button>
        <div class="dim small">{networkName(room.network)}{app.multiAccount(room.network) ? " · " + app.accountName(room.network, room.login_id) : ""}</div>
        {#if info?.topic}<p class="topic">{info.topic}</p>{/if}
      {/if}
    </div>

    <div class="quick">
      <button onclick={() => app.run(() => api.setMuted(room.id, room.muted ? 0 : -1))}>
        {#if room.muted}<Bell size={18} />{:else}<BellSlash size={18} />{/if}
        <span>{room.muted ? t("Unmute") : t("Mute")}</span>
      </button>
      <button onclick={() => app.run(() => api.setPinned(room.id, !room.pinned))}>
        <PushPin size={18} weight={room.pinned ? "fill" : "regular"} />
        <span>{room.pinned ? t("Unpin") : t("Pin")}</span>
      </button>
      <button onclick={() => app.run(() => api.setArchived(room.id, !room.archived))}>
        <Archive size={18} />
        <span>{room.archived ? t("Unarchive") : t("Archive")}</span>
      </button>
      <button onclick={exportChat}>
        <Export size={18} />
        <span>{t("Export chat")}</span>
      </button>
    </div>

    <div class="group">
      <div class="row">
        <span class="grow">{t("Ghost mode in this chat")}</span>
        <Switch checked={room.ghost} onchange={(v) => app.run(() => api.setRoomGhost(room.id, v))} />
      </div>
      {#if info?.caps.disappear}
        <div class="row">
          <span class="grow">{t("Disappearing messages")}</span>
          <Select
            value={info.disappear_ms}
            label={t("Disappearing messages")}
            onchange={(ms) => app.run(() => api.setDisappearing(room.id, ms))}
            options={DISAPPEAR.map((d) => ({ value: d.ms, label: d.ms ? t(d.label) : t("Off") }))}
          />
        </div>
      {/if}
    </div>

    {#if chatSet}
      <div class="group">
        <div class="row"><span class="grow"><span class="block">{t("Settings for this chat")}</span><span class="sub">{t("Each setting follows Mosaik's general setting, unless you choose otherwise for this chat. What you choose here wins.")}</span></span></div>
        {#each chatSet.items as it (it.key)}
          <div class="row">
            <span class="grow">{t(CHAT_SETTING[it.key] ?? it.key)}{#if !it.allowed}<span class="sub"> · {it.tier === "premium" ? "Premium" : "Plus"}</span>{/if}</span>
            <Segmented
              value={it.choice}
              options={[
                { id: "default", label: t("Same as general setting (%1)", it.app ? t("Yes") : t("No")) },
                { id: "on", label: t("Yes") },
                { id: "off", label: t("No") },
              ]}
              onchange={(v) => chooseSetting(it.key, v)}
            />
          </div>
        {/each}
        {#if chatSet.keeper && (chatSet.keeper.active || chatSet.keeper.history)}
          <div class="row">
            <span class="grow sub">
              {#if !chatSet.keeper.active}{t("Stopped: keeping is off in this chat.")}
              {:else if chatSet.keeper.waiting === "snapchat"}{t("Waiting for Snapchat to connect.")}
              {:else if chatSet.keeper.running}{t("Going over this chat's history: %1 of %2 messages", chatSet.keeper.done, chatSet.keeper.total)}
              {:else}{t("History gone over: %1 messages. New ones are kept as they come.", chatSet.keeper.total)}{/if}
              {#if chatSet.keeper.kept} · {t("%1 photos, videos and Snaps downloaded", chatSet.keeper.kept)}{/if}
              {#if chatSet.keeper.saved} · {t("%1 saved in chat", chatSet.keeper.saved)}{/if}
              {#if chatSet.keeper.gone} · {t("%1 no longer available", chatSet.keeper.gone)}{/if}
              {#if chatSet.keeper.phone_only} · {t("%1 timed Snaps: only on your phone's Snapchat", chatSet.keeper.phone_only)}{/if}
              {#if chatSet.keeper.unopened} · {t("%1 Snaps not opened yet: saved when you open them", chatSet.keeper.unopened)}{/if}
            </span>
          </div>
        {/if}
        <div class="row"><span class="grow sub">{t("What cannot be recovered: a message deleted before Mosaik received it, or while keeping deleted messages was off for this chat; a photo or video deleted before it was downloaded; a view once photo or Snap opened before keeping was on; Snapchat chats Snapchat deleted before Mosaik saw them.")}</span></div>
      </div>
    {/if}

    <div class="group">
      {#if info?.caps.invite_link}
        <button class="row clickable list-item" onclick={() => (app.modal = { name: "invite", arg: { roomId: room.id } })}>
          <span class="grow"><span class="block">{t("Invite link")}</span><span class="sub">{t("A new link that lets people join the group")}</span></span>
        </button>
      {/if}
      {#if room.ghost}
        <button class="row clickable list-item" onclick={() => app.run(() => api.markReadNetwork(room.id), "✓")}>
          <span class="grow"><span class="block">{t("Read your messages")}</span><span class="sub">{t("Tells %1 this chat is read", networkName(room.network))}</span></span>
        </button>
      {/if}
    </div>

    <input class="field" placeholder={t("Search in this chat")} bind:value={query} />
    {#if hits.length}
      <div class="group">
        {#each hits as h (h.event_id)}
          <button class="row clickable list-item" onclick={() => app.open(room.id, h.event_id)}>
            <span class="grow">
              <span class="ellipsis block">{h.snippet ? h.snippet.replace(/[\u0002\u0003]/g, "") : h.body}</span>
              <span class="sub">{h.sender_name} · {shortTime(h.ts)}</span>
            </span>
          </button>
        {/each}
      </div>
    {:else if query.trim().length >= 2}
      <p class="dim small">{t("No results")}</p>
    {/if}

    {#if info && info.children?.length}
      <div class="section-title">{room.network === "telegram" ? t("Topics") : t("Groups in this community")}</div>
      <div class="group">
        {#each info.children as c (c.id)}
          <button class="row clickable list-item" onclick={() => app.open(c.id)}>
            <Avatar name={c.name} src={c.avatar} size={26} />
            <span class="grow ellipsis">{c.name}</span>
          </button>
        {/each}
      </div>
    {/if}
    {#if info?.caps.new_topic}
      <button class="btn" onclick={() => (app.modal = { name: "topic", arg: { roomId: room.id } })}>+ {t("New topic")}</button>
    {/if}

    <!-- Contact activity (Premium): what the network told this computer about them. -->
    <div class="section-title">{t("Activity")} <span class="plan">PREMIUM</span></div>
    <div class="group">
      {#if !app.premium.premium}
        <div class="row"><span class="grow sub">{t("See when someone starts typing then stops without sending, when they are online and when they read your messages.")}</span></div>
        <button
          class="row clickable list-item"
          onclick={() => {
            app.view = "settings";
            app.settingsSection = "premium";
          }}>{t("Discover Premium")}</button
        >
      {:else}
        <div class="row">
          <span class="grow"><span class="block">{t("Notify me when they hesitate")}</span><span class="sub">{t("Started typing or recording, then sent nothing")}</span></span>
          <Switch checked={activity.alerts.h.includes(room.id)} onchange={(v) => activity.setAlert("h", room.id, v)} />
        </div>
        <div class="row">
          <span class="grow"><span class="block">{t("Notify me when they start typing")}</span><span class="sub">{t("As soon as they type or record, even if the chat is closed")}</span></span>
          <Switch checked={activity.alerts.t.includes(room.id)} onchange={(v) => activity.setAlert("t", room.id, v)} />
        </div>
        {#if acts.length === 0}
          <div class="row"><span class="grow sub">{t("Nothing yet. Mosaik notes what the network tells it from now on: typing, online status (while the chat is open), reads.")}</span></div>
        {:else}
          {#each actAll ? acts : acts.slice(0, 6) as e, i (i)}
            <div class="row act">
              <span class="akind {e.kind}"></span>
              <span class="grow"><span class="block">{actText(e)}</span><span class="sub">{shortTime(e.start)}</span></span>
            </div>
          {/each}
          {#if acts.length > 6}
            <button class="row clickable list-item" onclick={() => (actAll = !actAll)}>{actAll ? t("Show less") : t("Show all (%1)", acts.length)}</button>
          {/if}
          <button class="row clickable list-item danger-text" onclick={() => activity.clear(room.id)}>{t("Clear this chat's activity")}</button>
        {/if}
      {/if}
    </div>

    <!-- What the user keeps about this person, on this computer only (ContactNotes in Pro.kt). -->
    <div class="section-title">{t("Note")}</div>
    <div class="group card-note">
      <div class="row col">
        <textarea class="field" rows="2" placeholder={t("A note about this person, seen only by you")} value={card.note} onchange={(e) => setCard({ note: e.currentTarget.value })}></textarea>
      </div>
      <div class="row">
        <span class="grow">{t("Status")}</span>
        <Select value={card.status} label={t("Status")} onchange={(st) => setCard({ status: st as Card["status"] })} options={STATUSES.map((st) => ({ value: st, label: statusName(st) }))} />
      </div>
      {#if card.status || card.company || card.email || card.phone || showWork}
        <div class="row three">
          <input class="field" placeholder={t("Company")} value={card.company} onchange={(e) => setCard({ company: e.currentTarget.value })} />
          <input class="field" placeholder={t("Email")} value={card.email} onchange={(e) => setCard({ email: e.currentTarget.value })} />
          <input class="field" placeholder={t("Phone")} value={card.phone} onchange={(e) => setCard({ phone: e.currentTarget.value })} />
        </div>
      {:else}
        <button class="row clickable" onclick={() => (showWork = true)}><span class="sub">+ {t("Company, email, phone")}</span></button>
      {/if}
    </div>

    {#if info && (info.members.length > 1 || info.caps.members)}
      <div class="section-title members-title">
        <span>{t("%1 members", info.members.length)}</span>
        {#if info.caps.members && !room.is_dm}
          <button class="link-btn" onclick={() => (app.modal = { name: "add-member", arg: { roomId: room.id, network: room.network, login: room.login_id ?? "", name: room.name, done: load } })}>+ {t("Add")}</button>
        {/if}
      </div>
      <div class="group members">
        {#each info.members.slice(0, 200) as mb (mb.id)}
          <!-- svelte-ignore a11y_no_static_element_interactions -->
          <div class="row" oncontextmenu={(e) => memberMenu(e, mb)}>
            <Avatar name={mb.name} src={mb.avatar} size={28} />
            <span class="grow ellipsis">{mb.name || mb.id}</span>
            {#if mb.role}<span class="dim small">{mb.role}</span>{/if}
          </div>
        {/each}
      </div>
    {/if}

    <div class="tabs">
      <Segmented
        bind:value={tab}
        options={[
          { id: "media", label: t("Media") },
          { id: "files", label: t("Files") },
          { id: "links", label: t("Links") },
          { id: "starred", label: t("Starred") },
        ]}
      />
    </div>

    {#if tab === "media"}
      <div class="grid">
        {#each items as m (m.id)}
          <button class="cell" onclick={() => app.open(room.id, m.id)}>
            <img src={mediaSrc(m.content?.info?.thumbnail_url || m.content?.url)} alt="" loading="lazy" />
          </button>
        {/each}
      </div>
    {:else}
      <div class="group">
        {#each tab === "starred" ? starred : items as m (m.id)}
          <button class="row clickable list-item" onclick={() => app.open(room.id, m.id)}>
            <span class="grow">
              <span class="ellipsis block">{previewOf(m)}</span>
              <span class="sub">{m.sender_name} · {shortTime(m.ts)}</span>
            </span>
          </button>
        {/each}
      </div>
    {/if}

    <div class="group danger-zone">
      {#if info?.caps.block}
        <button class="row clickable danger" onclick={() => app.run(() => api.setBlocked(room.id, !info?.blocked))}>{info?.blocked ? t("Unblock") : t("Block")}</button>
      {/if}
      {#if info?.caps.leave}
        <button class="row clickable danger" onclick={() => app.run(() => api.setMembership(room.id, "", "leave"))}>{t("Leave group")}</button>
      {/if}
      <button class="row clickable danger" onclick={() => (app.modal = { name: "delete-chat", arg: room })}>{t("Delete chat")}</button>
    </div>
  </div>
</aside>

<style>
  .plan {
    font-size: 9.5px;
    font-weight: 700;
    padding: 1px 6px;
    margin-left: 4px;
    border-radius: 99px;
    background: color-mix(in srgb, var(--orange) 20%, transparent);
    color: var(--orange);
  }
  .akind {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    flex: none;
    background: var(--grey);
  }
  .akind.hesitated,
  .akind.recording_dropped {
    background: var(--orange);
  }
  .akind.typed,
  .akind.recorded {
    background: var(--green);
  }
  .akind.online {
    background: var(--teal);
  }
  .akind.read {
    background: var(--blue);
  }
  .danger-text {
    color: var(--red);
  }
  .info {
    width: clamp(280px, 24vw, 340px);
    flex: none;
    margin-left: 8px;
    border-radius: var(--r-panel);
    background: var(--sidebar);
    display: flex;
    flex-direction: column;
    overflow: hidden;
    animation: slide-in 0.32s var(--ease-out);
  }
  header {
    display: flex;
    justify-content: flex-start;
    padding: 8px;
  }
  .scroll {
    overflow-y: auto;
    padding: 0 12px 16px;
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  .hero {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 6px;
    text-align: center;
  }
  .title {
    font-size: 17px;
    font-weight: 700;
    margin-top: 6px;
  }
  .small {
    font-size: 12px;
  }
  .topic {
    margin: 4px 0 0;
    color: var(--text-2);
    font-size: 12.5px;
    white-space: pre-wrap;
  }
  .quick {
    display: grid;
    grid-template-columns: repeat(4, 1fr);
    gap: 6px;
  }
  .quick button {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 3px;
    padding: 8px 2px;
    border-radius: 12px;
    background: var(--card);
    color: var(--blue);
    font-size: 10.5px;
  }
  .quick button span {
    color: var(--text);
    text-align: center;
  }
  .sel {
    width: auto;
    padding: 4px 8px;
  }
  .row.col {
    flex-direction: column;
    align-items: stretch;
  }
  .card-note button.row {
    width: 100%;
    text-align: left;
  }
  .row.three {
    gap: 6px;
  }
  .row.three .field {
    flex: 1;
    min-width: 0;
  }
  .mini {
    width: 160px;
  }
  .members-title {
    display: flex;
    justify-content: space-between;
    align-items: center;
  }
  .link-btn {
    color: var(--blue);
    font-weight: 600;
    font-size: 12px;
    text-transform: none;
  }
  .members {
    max-height: 260px;
    overflow-y: auto;
  }
  .tabs {
    display: flex;
    justify-content: center;
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(3, 1fr);
    gap: 3px;
    border-radius: 12px;
    overflow: hidden;
  }
  .cell {
    aspect-ratio: 1;
    background: var(--fill);
  }
  .cell img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    display: block;
  }
  .list-item {
    width: 100%;
    text-align: left;
  }
  .block {
    display: block;
  }
  .photo {
    border-radius: 50%;
  }
  .photo:not(:disabled):hover {
    filter: brightness(0.9);
  }
  .danger {
    color: var(--red);
    width: 100%;
    text-align: left;
  }
  .section-title {
    padding: 4px 4px 0;
  }
  /* A large panel: no blur behind it (it is repainted at each scroll of the chat). */
  .info.glass {
    backdrop-filter: none;
    -webkit-backdrop-filter: none;
  }
  /* A mid-sized window: the panel goes over the chat rather than squeezing it. */
  @media (max-width: 1100px) {
    .info {
      position: absolute;
      top: 0;
      right: 0;
      bottom: 0;
      /* Under the window's buttons (App's topbar, z-index 20). */
      z-index: 15;
      background: var(--glass-strong);
      box-shadow: var(--shadow);
      animation: slide-in 0.32s var(--ease-out);
    }
  }
  @keyframes slide-in {
    from {
      opacity: 0;
      transform: translateX(24px);
    }
  }
</style>
