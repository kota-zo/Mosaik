<script lang="ts">
  import { hasUnread, inAll, isSnapOnly, unreadInAll, search as searchMessages, type Room, type SearchHit } from "../engine/models";
  import { networkName } from "../engine/networks";
  import { shortTime, t } from "../i18n";
  import { app, type View } from "../state/app.svelte";
  import Avatar from "../ui/Avatar.svelte";
  import NetworkGlyph from "../ui/NetworkGlyph.svelte";
  import { openMenu } from "../ui/menu.svelte";
  import { chatMenuItems } from "./chatMenu";
  import { pro } from "../state/pro.svelte";
  import ChatRow from "./ChatRow.svelte";
  import MagnifyingGlass from "phosphor-svelte/lib/MagnifyingGlass";
  import NotePencil from "phosphor-svelte/lib/NotePencil";
  import ChatsCircle from "phosphor-svelte/lib/ChatsCircle";
  import CircleDashed from "phosphor-svelte/lib/CircleDashed";
  import UserCircle from "phosphor-svelte/lib/UserCircle";
  import GearSix from "phosphor-svelte/lib/GearSix";
  import XCircle from "phosphor-svelte/lib/XCircle";
  import CaretDown from "phosphor-svelte/lib/CaretDown";
  import Archive from "phosphor-svelte/lib/Archive";
  import Tray from "phosphor-svelte/lib/Tray";
  import Moon from "phosphor-svelte/lib/Moon";
  import { focus } from "../state/focus.svelte";

  /** The focus modes, from the sidebar: one on goes off; else pick one (or make the first). */
  function focusMenu(e: MouseEvent) {
    if (focus.modes.length === 0) {
      app.view = "settings";
      app.settingsSection = "focus";
      return;
    }
    const on = focus.active;
    openMenu(e, [
      ...focus.modes.map((m) => ({
        label: `${m.emoji}  ${m.name}${on?.id === m.id ? "  ✓" : ""}`,
        action: () => focus.set(m.id, on?.id !== m.id),
      })),
      { separator: true, label: "" },
      {
        label: t("Focus settings…"),
        action: () => {
          app.view = "settings";
          app.settingsSection = "focus";
        },
      },
    ]);
  }

  let { narrow = false }: { narrow?: boolean } = $props();

  const TABS: { id: View; label: string; icon: any }[] = [
    { id: "chats", label: "Chats", icon: ChatsCircle },
    { id: "stories", label: "Stories", icon: CircleDashed },
    { id: "accounts", label: "Accounts", icon: UserCircle },
    { id: "settings", label: "Settings", icon: GearSix },
  ];

  /** Snapchat rows that are only Snaps stay in the Snapchat tab unless the user wants them in All. */
  /** The chats of folders kept apart from "All". */
  let apart = $derived(pro.apart(app.rooms));

  function shownInAll(r: Room): boolean {
    // The open chat keeps its place while it is read, even once it no longer belongs here.
    if (r.id === app.selected && app.view === "chats") return true;
    if (!inAll(r) || apart.has(r.id)) return false;
    if (app.prefs.snapsInAll || r.network !== "snapchat") return true;
    // A chat with a chat in it shows as any other, at its time, even when its latest thing is a Snap.
    return !isSnapOnly(r);
  }

  let filters = $derived.by(() => {
    const f: { id: string; label: string; network?: string; count: number }[] = [
      { id: "all", label: t("All"), count: app.rooms.filter((r) => shownInAll(r) && unreadInAll(r, app.prefs.snapsInAll) && !r.muted).length },
      { id: "unread", label: t("Unread"), count: 0 },
    ];
    for (const fo of pro.folders) {
      if (!fo.inBar) continue;
      f.push({ id: "folder:" + fo.name, label: fo.emoji + " " + fo.name, count: pro.members(fo.name, app.rooms).filter((r) => hasUnread(r) && !r.muted).length });
    }
    for (const n of app.connected) {
      if (app.prefs.hiddenNetworks.includes(n.id)) continue;
      f.push({ id: n.id, label: networkName(n.id), network: n.id, count: app.rooms.filter((r) => r.network === n.id && hasUnread(r) && !r.muted).length });
    }
    const requests = app.rooms.filter((r) => r.request).length;
    if (requests) f.push({ id: "requests", label: t("Requests"), count: requests });
    return f;
  });

  let list = $derived.by(() => {
    const f = app.filter;
    let rs: Room[];
    if (f === "archived") rs = app.archived;
    else if (f === "all") rs = app.rooms.filter((r) => shownInAll(r) && !r.request);
    else if (f === "unread") rs = app.rooms.filter((r) => inAll(r) && hasUnread(r));
    else if (f === "requests") rs = app.rooms.filter((r) => r.request);
    else if (f.startsWith("folder:")) rs = pro.members(f.slice(7), [...app.rooms, ...app.archived]);
    else rs = app.rooms.filter((r) => r.network === f && !r.request);
    return rs.slice().sort((a, b) => b.last_ts - a.last_ts);
  });

  let pinned = $derived(app.filter === "archived" ? [] : list.filter((r) => r.pinned).slice(0, 9));
  let rest = $derived(pinned.length ? list.filter((r) => !pinned.includes(r)) : list);

  /** Discord: direct messages first, then each server's channels by category. */
  let servers = $derived.by(() => {
    if (app.filter !== "discord") return null;
    const groups = new Map<string, Room[]>();
    for (const r of rest.filter((r) => r.server)) {
      const g = groups.get(r.server) ?? [];
      g.push(r);
      groups.set(r.server, g);
    }
    // As on Discord: the user's own order (their folders), servers not placed yet on top.
    const pos = (rooms: Room[]) => Math.max(...rooms.map((r) => r.server_pos));
    return [...groups.entries()].sort((a, b) => pos(a[1]) - pos(b[1])).map(([name, rooms]) => ({
      name,
      avatar: rooms[0]?.community_avatar ?? "",
      unread: rooms.some((r) => r.mention_unread > 0 || r.has_new),
      rooms: rooms.slice().sort((a, b) => a.category_pos - b.category_pos || a.channel_pos - b.channel_pos),
    }));
  });
  let collapsed = $state<Record<string, boolean>>({});

  // Search: chat names at once, messages from the engine's full-text index.
  let hits = $state<SearchHit[]>([]);
  let searchTimer: ReturnType<typeof setTimeout>;
  $effect(() => {
    const q = app.query.trim();
    clearTimeout(searchTimer);
    if (q.length < 2) {
      hits = [];
      return;
    }
    searchTimer = setTimeout(async () => (hits = await searchMessages(q, 40).catch(() => [])), 220);
  });
  let nameHits = $derived.by(() => {
    const q = app.query.trim().toLowerCase();
    if (!q) return [];
    return [...app.rooms, ...app.archived].filter((r) => r.name.toLowerCase().includes(q) || r.channel.toLowerCase().includes(q)).slice(0, 30);
  });

  function highlight(s: string): string {
    // The engine marks matches with \u0002…\u0003 in snippets (fts.rs MARK_START/MARK_END).
    const esc = s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
    return esc.replace(/\u0002(.*?)\u0003/g, (_m, a) => `<mark>${a}</mark>`);
  }
</script>

<aside class="sidebar glass" class:narrow>
  <div class="head" data-tauri-drag-region>
    <span class="title" data-tauri-drag-region>Mosaik</span>
    <button
      class="icon-btn focus-btn"
      class:on={!!focus.active}
      title={focus.active ? t("%1 is on", focus.active.name) : t("Focus")}
      aria-label={t("Focus")}
      onclick={focusMenu}
    >
      {#if focus.active}<span class="femoji">{focus.active.emoji}</span>{:else}<Moon size={18} />{/if}
    </button>
    <button class="icon-btn" title={t("New chat")} aria-label={t("New chat")} onclick={() => (app.modal = { name: "new-chat" })}>
      <NotePencil size={19} />
    </button>
  </div>

    <div class="search">
      <MagnifyingGlass size={14} />
      <input id="sidebar-search" placeholder={t("Search")} bind:value={app.query} spellcheck="false" autocomplete="off" />
      {#if app.query}
        <button class="clear" aria-label={t("Cancel")} onclick={() => (app.query = "")}><XCircle size={15} weight="fill" /></button>
      {/if}
    </div>

    {#if !app.query}
      <div
        class="chips"
        onwheel={(e) => {
          // A mouse wheel scrolls the row sideways (a trackpad already does).
          if (Math.abs(e.deltaY) > Math.abs(e.deltaX)) {
            e.currentTarget.scrollLeft += e.deltaY;
            e.preventDefault();
          }
        }}
      >
        {#each filters as f (f.id)}
          <button
            class="chip"
            class:on={app.filter === f.id}
            class:icon={!!f.network}
            title={f.network ? f.label : undefined}
            aria-label={f.network ? f.label : undefined}
            onclick={() => (app.filter = f.id)}
            oncontextmenu={(e) => {
              if (!f.id.startsWith("folder:")) return;
              const name = f.id.slice(7);
              openMenu(e, [
                { label: t("Edit the folder"), action: () => (app.modal = { name: "folder-edit", arg: { name } }) },
                { label: t("Message to the whole folder"), action: () => (app.modal = { name: "broadcast", arg: { folder: name } }) },
                { separator: true, label: "" },
                {
                  label: t("Delete the folder"),
                  danger: true,
                  action: () => {
                    if (confirm(t("Delete the folder “%1”? Its chats stay in the inbox.", name))) {
                      pro.deleteFolder(name);
                      if (app.filter === f.id) app.filter = "all";
                    }
                  },
                },
              ]);
            }}
          >
            <!-- A network: its badge alone (its name on hover). -->
            {#if f.network}<NetworkGlyph network={f.network} size={18} />{:else}<span>{f.label}</span>{/if}
            {#if f.count > 0 && f.id !== "unread"}<span class="n">{f.count}</span>{/if}
          </button>
        {/each}
      </div>
    {/if}

    <div class="list">
      {#if app.query}
        {#if nameHits.length}
          <div class="section-title">{t("Conversations")}</div>
          {#each nameHits as r (r.id)}<ChatRow room={r} />{/each}
        {/if}
        {#if hits.length}
          <div class="section-title">{t("Messages")}</div>
          {#each hits as h (h.event_id + h.room_id)}
            <button class="hit" onclick={() => app.open(h.room_id, h.event_id)}>
              <div class="hit-top">
                <NetworkGlyph network={h.network} size={14} />
                <span class="ellipsis hit-room">{h.room_name}</span>
                <span class="dim hit-time">{shortTime(h.ts)}</span>
              </div>
              <div class="hit-body">
                {#if h.sender_name}<b>{h.sender_name}: </b>{/if}{@html highlight(h.snippet || h.body)}
              </div>
            </button>
          {/each}
        {/if}
        {#if !nameHits.length && !hits.length}
          <p class="none dim">{t("No results")}</p>
        {/if}
      {:else}
        {#if pinned.length}
          <div class="pinned">
            {#each pinned as r (r.id)}
              <button
                class="pin"
                class:selected={app.selected === r.id}
                onclick={() => app.open(r.id)}
                oncontextmenu={(e) => openMenu(e, chatMenuItems(r))}
                title={r.name}
              >
                <Avatar name={r.name} src={r.avatar} size={56} network={r.network} />
                {#if hasUnread(r)}<span class="pin-dot"></span>{/if}
                <span class="pin-name ellipsis">{r.name.split(" ")[0]}</span>
              </button>
            {/each}
          </div>
        {/if}

        {#if servers}
          {#each rest.filter((r) => !r.server) as r (r.id)}<ChatRow room={r} />{/each}
          {#each servers as s (s.name)}
            <button class="server-head" onclick={() => (collapsed[s.name] = !collapsed[s.name])}>
              <Avatar name={s.name} src={s.avatar} size={22} square />
              <span class="ellipsis">{s.name}</span>
              {#if s.unread}<span class="srv-dot"></span>{/if}
              <span class="caret" class:shut={collapsed[s.name]}><CaretDown size={12} /></span>
            </button>
            {#if !collapsed[s.name]}
              {#each s.rooms as r (r.id)}<ChatRow room={r} />{/each}
            {/if}
          {/each}
        {:else}
          {#each rest as r (r.id)}<ChatRow room={r} />{/each}
        {/if}

        {#if list.length === 0}
          <div class="none">
            <Tray size={40} weight="thin" />
            <p class="dim">{t("No chats yet")}</p>
          </div>
        {/if}

        {#if app.filter !== "archived" && app.archived.length}
          <button class="archived-row" onclick={() => (app.filter = "archived")}>
            <Archive size={16} /> {t("Archived")} <span class="dim">{app.archived.length}</span>
          </button>
        {:else if app.filter === "archived"}
          <button class="archived-row" onclick={() => (app.filter = "all")}>‹ {t("All")}</button>
        {/if}
      {/if}
    </div>

  <nav class="tabs" style:--n={TABS.length} style:--i={Math.max(0, TABS.findIndex((x) => x.id === app.view))}>
    <!-- The current tab's pill, sliding from one tab to the next. -->
    <span class="pill" aria-hidden="true"></span>
    {#each TABS as tab (tab.id)}
      <button
        class="tab"
        class:on={app.view === tab.id}
        title={t(tab.label)}
        aria-label={t(tab.label)}
        onclick={() => {
          app.view = tab.id;
          if (tab.id === "chats" && narrow) app.selected = null;
        }}
      >
        <tab.icon size={21} weight={app.view === tab.id ? "fill" : "regular"} />
        <span>{t(tab.label)}</span>
        {#if tab.id === "chats" && app.unreadTotal > 0}<span class="badge">{app.unreadTotal > 99 ? "99+" : app.unreadTotal}</span>{/if}
      </button>
    {/each}
  </nav>
</aside>

<style>
  .focus-btn.on {
    background: color-mix(in srgb, var(--indigo) 22%, transparent);
  }
  .femoji {
    font-size: 15px;
    line-height: 1;
  }
  .sidebar {
    --sidebar-solid: color-mix(in srgb, var(--window) 82%, var(--bg));
    width: clamp(290px, 27vw, 380px);
    flex: none;
    display: flex;
    flex-direction: column;
    border-radius: var(--r-panel);
    transition: width 0.25s cubic-bezier(0.2, 0.8, 0.2, 1);
    background: var(--sidebar);
    margin-right: 8px;
    overflow: hidden;
    position: relative;
    z-index: 5;
  }
  .sidebar.narrow {
    width: 100%;
    margin-right: 0;
  }
  .head {
    display: flex;
    align-items: center;
    padding: 12px 12px 6px 18px;
    gap: 6px;
  }
  .title {
    flex: 1;
    font-family: var(--font-display);
    font-weight: 700;
    font-size: 20px;
    letter-spacing: -0.01em;
  }
  .search {
    display: flex;
    align-items: center;
    gap: 7px;
    margin: 4px 12px 8px;
    padding: 0 10px;
    height: 34px;
    border-radius: 999px;
    background: var(--fill);
    color: var(--text-2);
  }
  .search:focus-within {
    box-shadow: 0 0 0 3px color-mix(in srgb, var(--blue) 35%, transparent);
  }
  .search input {
    flex: 1;
    border: none;
    outline: none;
    background: none;
    font-size: 13.5px;
    color: var(--text);
  }
  .clear {
    display: flex;
    color: var(--text-3);
  }
  .chips {
    display: flex;
    gap: 6px;
    padding: 0 12px 8px;
    overflow-x: auto;
    scrollbar-width: none;
    flex: none;
  }
  .chips::-webkit-scrollbar {
    display: none;
  }
  .chip {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    padding: 4px 10px;
    border-radius: 999px;
    background: var(--fill);
    font-size: 12px;
    font-weight: 500;
    white-space: nowrap;
    flex: none;
    transition: background 0.2s, color 0.2s, transform 0.2s var(--ease-spring);
  }
  .chip:active {
    transform: scale(0.94);
  }
  .chip:hover {
    background: var(--fill-strong);
  }
  .chip.on {
    background: var(--text);
    color: var(--window);
  }
  .chip.icon {
    padding: 3px 7px 3px 4px;
  }
  .chip.icon:not(:has(.n)) {
    padding-right: 4px;
  }
  .chip .n {
    font-size: 11px;
    opacity: 0.7;
  }
  .list {
    flex: 1;
    overflow-y: scroll;
    padding: 0 8px 8px;
  }
  .pinned {
    display: grid;
    grid-template-columns: repeat(3, 1fr);
    gap: 10px 6px;
    padding: 6px 4px 12px;
    border-bottom: 0.5px solid var(--separator);
    margin-bottom: 6px;
  }
  .pin {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 5px;
    padding: 6px 2px;
    border-radius: 14px;
    position: relative;
    min-width: 0;
    --badge-ring: var(--sidebar-solid);
  }
  .pin:hover {
    background: var(--hover);
  }
  .pin.selected {
    background: color-mix(in srgb, var(--selection) 16%, transparent);
  }
  .pin-name {
    font-size: 12px;
    max-width: 100%;
    color: var(--text);
  }
  .pin-dot {
    position: absolute;
    top: 6px;
    left: 18%;
    width: 11px;
    height: 11px;
    border-radius: 50%;
    background: var(--blue);
    box-shadow: 0 0 0 2px var(--sidebar-solid);
  }
  .section-title {
    padding-left: 8px;
  }
  .hit {
    display: block;
    width: 100%;
    text-align: left;
    padding: 8px 10px;
    border-radius: 10px;
  }
  .hit:hover {
    background: var(--hover);
  }
  .hit-top {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .hit-room {
    font-weight: 600;
    flex: 1;
  }
  .hit-time {
    font-size: 11.5px;
  }
  .hit-body {
    font-size: 12.5px;
    color: var(--text-2);
    margin-top: 2px;
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
  }
  .hit-body :global(mark) {
    background: color-mix(in srgb, var(--yellow) 55%, transparent);
    color: inherit;
    border-radius: 3px;
  }
  .none {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 8px;
    padding: 40px 10px;
    color: var(--text-3);
    text-align: center;
  }
  .server-head {
    display: flex;
    align-items: center;
    gap: 8px;
    width: 100%;
    padding: 10px 8px 4px;
    font-weight: 600;
    font-size: 12.5px;
    color: var(--text-2);
  }
  .server-head .ellipsis {
    flex: 1;
    text-align: left;
  }
  .srv-dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--text);
  }
  .caret {
    display: flex;
    transition: transform 0.15s;
  }
  .caret.shut {
    transform: rotate(-90deg);
  }
  .archived-row {
    display: flex;
    align-items: center;
    gap: 8px;
    width: 100%;
    padding: 12px 14px;
    color: var(--text-2);
    border-radius: 10px;
  }
  .archived-row:hover {
    background: var(--hover);
  }
  .tabs {
    position: relative;
    display: grid;
    grid-template-columns: repeat(var(--n), 1fr);
    padding: 6px 6px 8px;
    border-top: 0.5px solid var(--separator);
  }
  .pill {
    position: absolute;
    top: 6px;
    bottom: 8px;
    left: 6px;
    width: calc((100% - 12px) / var(--n));
    padding: 0 6px;
    transform: translateX(calc(var(--i) * 100%));
    transition: transform 0.42s var(--ease-spring);
    pointer-events: none;
  }
  .pill::before {
    content: "";
    position: absolute;
    inset: 0 8px;
    border-radius: 12px;
    background: color-mix(in srgb, var(--blue) 14%, transparent);
  }
  .tab {
    position: relative;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 2px;
    padding: 4px 6px;
    border-radius: 10px;
    color: var(--text-2);
    font-size: 10px;
    font-weight: 500;
    min-width: 56px;
    transition: color 0.2s, transform 0.2s var(--ease-spring);
  }
  .tab:active {
    transform: scale(0.92);
  }
  .tab:hover {
    color: var(--text);
  }
  .tab.on {
    color: var(--blue);
  }
  .badge {
    position: absolute;
    top: 0;
    left: calc(50% + 6px);
    min-width: 16px;
    height: 16px;
    padding: 0 4px;
    border-radius: 8px;
    background: var(--red);
    color: #fff;
    font-size: 10px;
    font-weight: 600;
    display: flex;
    align-items: center;
    justify-content: center;
  }
  /* Only the window's still backdrop is behind it: a blur there costs at every scroll and shows nothing. */
  .sidebar.glass {
    backdrop-filter: none;
    -webkit-backdrop-filter: none;
  }
</style>
