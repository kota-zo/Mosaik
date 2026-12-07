<script lang="ts" module>
  // The audience of the user's own Instagram account (Android's Audience.kt): who follows it or
  // no longer does since the last check, and who doesn't follow back. Only ever the connected
  // account itself, kept on this computer only, read again at most once an hour.

  export interface APerson {
    id: string;
    username: string;
    name: string;
    pic: string;
  }
  interface AEvent {
    at: number;
    gained: boolean;
    who: APerson;
  }
  interface ACount {
    at: number;
    followers: number;
    following: number;
  }
  export interface AData {
    username: string;
    at: number;
    followers: Record<string, APerson>;
    following: Record<string, APerson>;
    events: AEvent[];
    counts: ACount[];
  }
  const EMPTY: AData = { username: "", at: 0, followers: {}, following: {}, events: [], counts: [] };
  const KEY = (account: string) => "mosaik.audience." + account.replace(/[^A-Za-z0-9]/g, "");
  /** Larger accounts would take too many reads. */
  const MAX = 4000;
  /** Not read again sooner than this: Instagram limits accounts that read too much. */
  export const EVERY_MS = 3_600_000;

  // Kept across visits of the tab while the app runs (a check goes on in the background).
  const audience = $state<{ data: AData; account: string; progress: number | null; error: string; live: [number, number] | null }>({
    data: EMPTY,
    account: "",
    progress: null,
    error: "",
    live: null,
  });
  let stopping = false;
</script>

<script lang="ts">
  import { onMount } from "svelte";
  import { errText } from "../util/said";
  import { api } from "../engine/models";
  import { parse } from "../engine/transport";
  import { fullDate, t } from "../i18n";
  import { app } from "../state/app.svelte";
  import Avatar from "../ui/Avatar.svelte";
  import Modal from "../ui/Modal.svelte";
  import Segmented from "../ui/Segmented.svelte";
  import Spinner from "../ui/Spinner.svelte";
  import ArrowClockwise from "phosphor-svelte/lib/ArrowClockwise";

  let { loginId, onprofile }: { loginId: string; onprofile: (username: string) => void } = $props();

  // Nothing new before a second check: open on who doesn't follow back.
  let tab = $state(audience.data.events.length ? "new" : "notback");
  let erasing = $state(false);
  let d = $derived(audience.data);

  async function me(): Promise<[string, string]> {
    const o = parse<any>(await api.myProfile("instagram", loginId), {});
    if (!o?.login_id) throw new Error(t("Instagram is not connected"));
    return [o.login_id, o.username ?? ""];
  }

  function readKept(id: string): AData {
    try {
      return { ...EMPTY, ...JSON.parse(localStorage.getItem(KEY(id)) ?? "{}") };
    } catch {
      return EMPTY;
    }
  }
  function save() {
    if (!audience.account) return;
    try {
      localStorage.setItem(KEY(audience.account), JSON.stringify(audience.data));
    } catch {
      /* full */
    }
  }

  onMount(async () => {
    try {
      const [id, username] = await me();
      if (audience.account !== id || audience.data.at === 0) {
        audience.account = id;
        audience.data = { ...readKept(id), username };
      }
      const p = parse<any>(await api.instagramProfile(loginId, username || id).catch(() => ""), null);
      if (p) audience.live = [p.followers ?? 0, p.following ?? 0];
      if (Date.now() - audience.data.at > EVERY_MS) check();
    } catch (e) {
      audience.error = errText(e);
    }
  });

  async function all(id: string, kind: string, count: number, read: (n: number) => void): Promise<Record<string, APerson>> {
    const out: Record<string, APerson> = {};
    let next = "";
    for (;;) {
      if (stopping) throw new Error(t("Stopped"));
      const o = parse<any>(await api.instagramFollows(loginId, id, kind, next, "", count), {});
      const page: any[] = o.users ?? [];
      for (const u of page) out[u.id] = { id: u.id, username: u.username ?? "", name: u.full_name ?? "", pic: u.pic ?? "" };
      read(Object.keys(out).length);
      const more: string = o.next ?? "";
      if (!more || page.length === 0) return out;
      if (Object.keys(out).length >= MAX) throw new Error(t("This account has more people than Mosaik can read (%1).", MAX));
      if (more === next) throw new Error(t("Instagram sent only a part of the list. Try again later."));
      next = more;
      // About as fast as someone scrolling the list.
      await new Promise((r) => setTimeout(r, 400 + Math.random() * 500));
    }
  }

  async function check() {
    if (audience.progress != null) return;
    audience.error = "";
    audience.progress = 0;
    stopping = false;
    try {
      const [id, username] = await me();
      const was = readKept(id);
      // Read up to the end or not at all: a half list would show people as gone.
      const read = [0, 0];
      const [followers, following] = await Promise.all([
        all(id, "followers", 25, (n) => ((read[0] = n), (audience.progress = read[0] + read[1]))),
        all(id, "following", 200, (n) => ((read[1] = n), (audience.progress = read[0] + read[1]))),
      ]);
      const now = Date.now();
      const events: AEvent[] =
        was.at === 0
          ? []
          : [
              ...Object.values(followers).filter((p) => !was.followers[p.id]).map((who) => ({ at: now, gained: true, who })),
              ...Object.values(was.followers).filter((p) => !followers[p.id]).map((who) => ({ at: now, gained: false, who })),
            ];
      audience.account = id;
      audience.data = {
        username,
        at: now,
        followers,
        following,
        events: [...events, ...was.events].slice(0, 2000),
        counts: [...was.counts, { at: now, followers: Object.keys(followers).length, following: Object.keys(following).length }].slice(-400),
      };
      audience.live = [Object.keys(followers).length, Object.keys(following).length];
      save();
    } catch (e) {
      audience.error = errText(e);
    } finally {
      audience.progress = null;
    }
  }

  function erase() {
    stopping = true;
    if (audience.account) localStorage.removeItem(KEY(audience.account));
    audience.data = { ...EMPTY, username: audience.data.username };
    erasing = false;
  }

  let notBack = $derived(Object.values(d.following).filter((p) => !d.followers[p.id]));
  let fans = $derived(Object.values(d.followers).filter((p) => !d.following[p.id]));
  let shown = $derived.by((): { who: APerson; at?: number }[] => {
    if (tab === "new") return d.events.filter((e) => e.gained).map((e) => ({ who: e.who, at: e.at }));
    if (tab === "gone") return d.events.filter((e) => !e.gained).map((e) => ({ who: e.who, at: e.at }));
    if (tab === "notback") return notBack.map((who) => ({ who }));
    return fans.map((who) => ({ who }));
  });

  // The followers' line over the checks.
  let line = $derived(d.counts.map((c) => c.followers));
  let path = $derived.by(() => {
    if (line.length < 2) return "";
    const lo = Math.min(...line);
    const hi = Math.max(...line);
    const span = Math.max(1, hi - lo);
    return line.map((v, i) => `${i ? "L" : "M"}${((i / (line.length - 1)) * 300).toFixed(1)},${(56 - ((v - lo) / span) * 50).toFixed(1)}`).join(" ");
  });
  let nextIn = $derived(Math.max(0, Math.ceil((EVERY_MS - (Date.now() - d.at)) / 60_000)));
</script>

<div class="aud">
  <div class="kpis">
    <div class="kpi"><b>{audience.live?.[0] ?? Object.keys(d.followers).length}</b><span>{t("followers")}</span></div>
    <div class="kpi"><b>{audience.live?.[1] ?? Object.keys(d.following).length}</b><span>{t("following")}</span></div>
    <div class="kpi"><b>{d.at ? notBack.length : "–"}</b><span>{t("don't follow back")}</span></div>
  </div>

  {#if path}
    <div class="chart">
      <svg viewBox="0 0 300 60" preserveAspectRatio="none"><path d={path} fill="none" stroke="var(--pink)" stroke-width="2" vector-effect="non-scaling-stroke" /></svg>
      <span class="sub">{t("Followers at each check: %1 to %2", Math.min(...line), Math.max(...line))}</span>
    </div>
  {/if}

  <div class="bar">
    <span class="sub grow">
      {#if d.at}{t("Last check: %1", fullDate(d.at))}{:else}{t("The first check keeps the list of your followers on this computer. The next ones show who came and who left.")}{/if}
    </span>
    {#if audience.progress != null}
      <button class="btn" onclick={() => (stopping = true)}><Spinner size={13} /> {t("%1 people read · Stop", audience.progress)}</button>
    {:else if Date.now() - d.at > EVERY_MS}
      <button class="btn primary" onclick={check}><ArrowClockwise size={14} /> {t("Check now")}</button>
    {:else}
      <span class="sub">{t("Next check in %1 min", nextIn)}</span>
    {/if}
  </div>
  {#if audience.error}<p class="err">{audience.error}</p>{/if}

  {#if d.at}
    <Segmented
      bind:value={tab}
      options={[
        { id: "new", label: t("New") + ` (${d.events.filter((e) => e.gained).length})` },
        { id: "gone", label: t("Gone") + ` (${d.events.filter((e) => !e.gained).length})` },
        { id: "notback", label: t("Don't follow back") + ` (${notBack.length})` },
        { id: "fans", label: t("You don't follow back") + ` (${fans.length})` },
      ]}
    />
    <div class="group list">
      {#if shown.length === 0}
        <div class="row dim">{t("Nothing here")}</div>
      {:else}
        {#each shown.slice(0, 500) as s, i (s.who.id + i)}
          <button class="row clickable" onclick={() => onprofile(s.who.username)}>
            <Avatar name={s.who.name || s.who.username} src={s.who.pic} size={34} />
            <span class="grow">
              <span class="ellipsis b">{s.who.username}</span>
              <span class="ellipsis sub">{s.who.name}{s.at ? " · " + fullDate(s.at) : ""}</span>
            </span>
          </button>
        {/each}
      {/if}
    </div>
  {/if}

  <p class="fine">
    {t("Only your own account, kept on this computer and read again at most once an hour, when you open it. Someone may be in \"Gone\" because they closed their account or blocked you.")}
    {#if d.at}<button class="link" onclick={() => (erasing = true)}>{t("Erase this data")}</button>{/if}
  </p>
</div>

{#if erasing}
  <Modal onclose={() => (erasing = false)} width={400} title={t("Erase this data")}>
    <p>{t("The lists and their history go from this computer. Nothing changes on Instagram.")}</p>
    <div class="actions">
      <button class="btn" onclick={() => (erasing = false)}>{t("Cancel")}</button>
      <button class="btn danger" onclick={erase}>{t("Erase")}</button>
    </div>
  </Modal>
{/if}

<style>
  .aud {
    display: flex;
    flex-direction: column;
    gap: 12px;
    max-width: 680px;
    margin: 0 auto;
    width: 100%;
  }
  .kpis {
    display: grid;
    grid-template-columns: repeat(3, 1fr);
    gap: 10px;
  }
  .kpi {
    display: flex;
    flex-direction: column;
    align-items: center;
    padding: 14px 8px;
    border-radius: 14px;
    background: var(--card);
    box-shadow: var(--shadow-soft);
  }
  .kpi b {
    font-family: var(--font-display);
    font-size: 22px;
  }
  .kpi span {
    font-size: 12px;
    color: var(--text-2);
  }
  .chart {
    padding: 10px 12px;
    border-radius: 14px;
    background: var(--card);
  }
  .chart svg {
    width: 100%;
    height: 60px;
    display: block;
  }
  .bar {
    display: flex;
    align-items: center;
    gap: 10px;
  }
  .bar .btn {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .grow {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
  }
  .sub {
    font-size: 12px;
    color: var(--text-2);
  }
  .b {
    font-weight: 600;
  }
  .list {
    max-height: 52vh;
    overflow-y: auto;
  }
  .row.clickable {
    width: 100%;
    text-align: left;
  }
  .err {
    color: var(--red);
    margin: 0;
    font-size: 12.5px;
  }
  .fine {
    font-size: 11.5px;
    color: var(--text-3);
    margin: 4px 0 0;
  }
  .link {
    color: var(--blue);
    text-decoration: underline;
    font-size: 11.5px;
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    margin-top: 12px;
  }
</style>
