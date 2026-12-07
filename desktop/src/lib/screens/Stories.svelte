<script lang="ts">
  import { untrack } from "svelte";
  import { api, ghost as loadGhost, snapStories, statuses, type StatusGroup } from "../engine/models";
  import { networkName } from "../engine/networks";
  import { parse } from "../engine/transport";
  import { t } from "../i18n";
  import { app } from "../state/app.svelte";
  import Avatar from "../ui/Avatar.svelte";
  import Spinner from "../ui/Spinner.svelte";
  import StoryViewer, { type StoryItem, type StoryPerson } from "./StoryViewer.svelte";
  import StoryComposer from "./StoryComposer.svelte";
  import { openMenu } from "../ui/menu.svelte";
  import { toast } from "../state/toast.svelte";
  import Plus from "phosphor-svelte/lib/Plus";
  import ArrowClockwise from "phosphor-svelte/lib/ArrowClockwise";
  import Segmented from "../ui/Segmented.svelte";
  import Notes from "./Notes.svelte";
  import Audience from "./Audience.svelte";
  import { openUrl } from "@tauri-apps/plugin-opener";
  import { inTauri } from "../engine/transport";

  let loading = $state(true);
  let statusGroups = $state<StatusGroup[]>([]);
  let snapGroups = $state<StatusGroup[]>([]);
  let igTray = $state<any[]>([]);
  let viewer = $state<{ people: StoryPerson[]; start: number } | null>(null);
  let ghostStories = $state(false);
  let composing = $state(false);

  let igLogin = $derived(app.defaultLogin("instagram"));
  let snapLogins = $derived(app.networks.find((n) => n.id === "snapchat")?.logins.map((l) => l.id) ?? []);
  let hasSnap = $derived(snapLogins.length > 0);

  async function load() {
    loading = true;
    const [s, sn, ig, g] = await Promise.all([
      statuses().catch(() => []),
      // Each Snapchat account's friends' stories, filed under that account.
      hasSnap ? Promise.all(snapLogins.map((l) => snapStories(l).catch(() => []))).then((x) => x.flat()) : Promise.resolve([]),
      // Every Instagram account's tray at once (""): each person says the account it was read with.
      igLogin ? api.instagramStories("").then((x) => parse<any[]>(x, [])).catch(() => []) : Promise.resolve([]),
      loadGhost().catch(() => null),
    ]);
    statusGroups = s;
    snapGroups = sn;
    igTray = ig;
    ghostStories = !!g?.stories;
    loading = false;
  }
  $effect(() => {
    igLogin;
    hasSnap;
    untrack(load);
  });

  function itemOf(i: { id: string; ts: number; content: any; seen: boolean }): StoryItem {
    const c = i.content ?? {};
    const video = c.msgtype === "m.video";
    return {
      id: i.id,
      ts: i.ts,
      url: c.url ?? "",
      thumb: c.info?.thumbnail_url ?? c.thumbnail_url ?? "",
      video,
      text: c.msgtype === "m.text" ? c.body : c.body && c.msgtype !== "m.image" && c.msgtype !== "m.video" ? c.body : (c.caption ?? ""),
      bg: c.background_argb ? argb(c.background_argb) : undefined,
      seen: i.seen,
      raw: c,
    };
  }
  function argb(n: number): string {
    const u = n >>> 0;
    return `rgb(${(u >> 16) & 255}, ${(u >> 8) & 255}, ${u & 255})`;
  }

  // WhatsApp, Signal… statuses: seen through the engine (it hides it in ghost mode).
  function statusPeople(groups: StatusGroup[]): StoryPerson[] {
    return groups.map((g) => ({
      key: "s" + g.room_id + g.sender,
      name: g.sender_name,
      avatar: g.avatar,
      network: g.network,
      load: async () => g.items.map(itemOf),
      seen: (it) => api.markStatusSeen(g.room_id, it.id, !ghostStories).catch(() => {}),
      reply: g.room_id ? (it, text) => api.sendText(g.room_id, text, it.id).then(() => {}) : undefined,
    }));
  }

  function snapPeople(groups: StatusGroup[]): StoryPerson[] {
    return groups.map((g) => ({
      key: "sc" + (g.login ?? "") + g.sender,
      name: g.sender_name,
      avatar: g.avatar,
      network: "snapchat",
      account: g.login && app.multiAccount("snapchat") ? app.accountName("snapchat", g.login) : undefined,
      load: async () => g.items.map(itemOf),
      seen: (it) =>
        api.snapchatStorySeen(g.login ?? "", it.id, it.raw?.snap_owner || g.sender, it.raw?.created_ms ?? 0, it.raw?.expires_ms ?? 0, !ghostStories).catch(() => {}),
    }));
  }

  function igPeople(tray: any[]): StoryPerson[] {
    return tray.map((u) => {
      const login: string = u.login || igLogin;
      return {
      key: "ig" + login + u.user_id,
      name: u.name || u.username,
      avatar: u.pic,
      network: "instagram",
      account: app.multiAccount("instagram") ? app.accountName("instagram", login) : undefined,
      load: async () =>
        parse<any[]>(await api.instagramStoryItems(login, u.user_id).catch(() => "[]"), []).map((it) => ({
          id: it.id,
          ts: it.ts ?? 0,
          url: it.kind === "video" ? it.video : it.image,
          thumb: it.image,
          video: it.kind === "video",
          seen: !!it.seen,
          liked: !!it.liked,
          raw: it,
        })),
      seen: (it) => {
        const r = it.raw ?? {};
        if (ghostStories) api.instagramStorySeenHere(login, r.media_id ?? it.id, r.owner_id ?? u.user_id, r.taken_at ?? 0).catch(() => {});
        else api.instagramStorySeen(login, r.owner_id ?? u.user_id, r.media_id ?? it.id, r.owner_id ?? u.user_id, r.taken_at ?? 0).catch(() => {});
      },
      like: (it, on) => api.instagramStoryLike(login, it.id, on),
      vote: async (it, pollId, index) => parse<number[]>(await api.instagramStoryPollVote(login, it.raw?.media_id ?? it.id, pollId, index), []),
      };
    });
  }

  /** In ghost mode: tells an Instagram account its stories watched here were seen after all. */
  function personMenu(e: MouseEvent, sectionTitle: string, i: number) {
    if (sectionTitle !== "Instagram" || !ghostStories) return;
    const u = igTray[i];
    if (!u) return;
    openMenu(e, [
      {
        label: t("Tell them I saw it"),
        action: () => app.run(() => api.instagramStorySendSeen(u.login || igLogin, u.user_id), t("Done")),
      },
    ]);
  }

  let sections = $derived(
    [
      { title: "Instagram", people: igPeople(igTray), seen: igTray.map((u) => !!u.seen), close: igTray.map((u) => !!u.close_friends) },
      { title: t("Stories") + " · WhatsApp / Signal", people: statusPeople(statusGroups), seen: statusGroups.map((g) => g.all_seen), close: [] as boolean[] },
      { title: "Snapchat", people: snapPeople(snapGroups), seen: snapGroups.map((g) => g.all_seen), close: [] as boolean[] },
    ].filter((s) => s.people.length),
  );

  // Networks whose stories can be posted from here (the composer lists the accounts).
  // Stories, Instagram's notes and the account's audience, in one place.
  let tab = $state("stories");
  let tabs = $derived([
    { id: "stories", label: t("Stories") },
    ...(igLogin ? [{ id: "notes", label: t("Notes") }, { id: "audience", label: t("My audience") }] : []),
  ]);
  $effect(() => {
    if (!tabs.some((x) => x.id === tab)) tab = "stories";
  });
  function igProfile(username: string) {
    const url = "https://www.instagram.com/" + encodeURIComponent(username) + "/";
    if (inTauri) openUrl(url).catch(() => {});
    else window.open(url, "_blank");
  }

  let canPost = $derived(app.connected.some((n) => ["instagram", "whatsapp", "telegram", "snapchat", "messenger", "signal"].includes(n.id)));
</script>

<div class="page">
  <div class="inner">
    <div class="title-row">
      <h1>{t("Stories")}</h1>
      {#if tab === "stories"}<button class="icon-btn" aria-label={t("Refresh")} title={t("Refresh")} onclick={load}><ArrowClockwise size={17} /></button>{/if}
      <span class="sp"></span>
      {#if canPost && tab === "stories"}<button class="btn primary" onclick={() => (composing = true)}><Plus size={14} weight="bold" /> {t("New story")}</button>{/if}
    </div>
    {#if tabs.length > 1}<div class="tabs"><Segmented bind:value={tab} options={tabs} /></div>{/if}

    {#if tab === "notes"}
      <Notes loginId={igLogin} />
    {:else if tab === "audience"}
      <Audience loginId={igLogin} onprofile={igProfile} />
    {:else}
    {#if ghostStories}<p class="dim note">👻 {t("Watch stories secretly")}</p>{/if}

    {#if loading}
      <div class="center"><Spinner size={24} /></div>
    {:else if sections.length === 0}
      <div class="center dim">{t("Nothing here yet")}</div>
    {:else}
      {#each sections as s (s.title)}
        <div class="section-title">{s.title}</div>
        <div class="tray">
          {#each s.people as p, i (p.key)}
            <button class="person" onclick={() => (viewer = { people: s.people, start: i })} oncontextmenu={(e) => personMenu(e, s.title, i)}>
              <Avatar name={p.name} src={p.avatar} size={64} ring={s.close[i] ? "close" : s.seen[i] ? "seen" : "new"} />
              <span class="ellipsis pname">{p.name}</span>
              <span class="net">{networkName(p.network)}</span>
            </button>
          {/each}
        </div>
      {/each}
    {/if}
    {/if}
  </div>
</div>

{#if composing}
  <StoryComposer
    onclose={(posted) => {
      composing = false;
      if (posted) {
        toast(t("Story posted"));
        load();
      }
    }}
  />
{/if}

{#if viewer}
  <StoryViewer
    people={viewer.people}
    start={viewer.start}
    onclose={() => {
      viewer = null;
      load();
    }}
  />
{/if}

<style>
  .page {
    flex: 1;
    overflow-y: auto;
    padding: 46px 28px 28px;
  }
  .inner {
    max-width: 900px;
    margin: 0 auto;
  }
  .title-row {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .sp {
    flex: 1;
  }
  .tabs {
    display: flex;
    margin: 4px 0 14px;
  }
  h1 {
    font-family: var(--font-display);
    font-size: 26px;
    margin: 0;
  }
  .note {
    margin: 4px 0 0;
    font-size: 12px;
  }
  .tray {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(92px, 1fr));
    gap: 14px 8px;
    padding: 6px 0 10px;
  }
  .person {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 4px;
    padding: 6px 2px;
    border-radius: 14px;
    min-width: 0;
  }
  .person:hover {
    background: var(--hover);
  }
  .pname {
    font-size: 12px;
    max-width: 100%;
  }
  .net {
    font-size: 10.5px;
    color: var(--text-3);
  }
  .center {
    display: flex;
    justify-content: center;
    padding: 60px;
  }
</style>
