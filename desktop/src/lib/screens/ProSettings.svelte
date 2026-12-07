<script lang="ts">
  // Settings › Tools: folders, quick replies, the away message and broadcasts (ProScreens.kt).
  import Select from "../ui/Select.svelte";
  import { networkName } from "../engine/networks";
  import { lang, t } from "../i18n";
  import { app, api } from "../state/app.svelte";
  import { pro, type QuickReply } from "../state/pro.svelte";
  import NetworkGlyph from "../ui/NetworkGlyph.svelte";
  import Switch from "../ui/Switch.svelte";
  import CaretUp from "phosphor-svelte/lib/CaretUp";
  import CaretDown from "phosphor-svelte/lib/CaretDown";

  // ---- Quick replies ----
  let editing = $state<{ was: string; r: QuickReply } | null>(null);
  let replyError = $state("");
  function saveReply() {
    if (!editing) return;
    if (!pro.saveReply(editing.was, editing.r)) {
      replyError = !editing.r.shortcut.trim() || !editing.r.text.trim() ? t("A shortcut and a text are needed.") : t("Another reply has that shortcut.");
      return;
    }
    editing = null;
    replyError = "";
  }

  // ---- Away message ----
  let away = $state({ ...pro.away, workDays: [...pro.away.workDays], networks: [...pro.away.networks] });
  const hhmm = (min: number) => `${String(Math.floor(min / 60)).padStart(2, "0")}:${String(min % 60).padStart(2, "0")}`;
  /** "9", "9:30", "09h30" → minutes of the day (null when it isn't a time). */
  const minutes = (s: string): number | null => {
    const m = /^\s*(\d{1,2})(?:\s*[:hH.]\s*(\d{2})?)?\s*$/.exec(s);
    if (!m) return null;
    const h = Number(m[1]);
    const mm = Number(m[2] ?? 0);
    return h < 24 && mm < 60 ? h * 60 + mm : null;
  };
  function setTime(key: "from" | "to", el: HTMLInputElement) {
    const v = minutes(el.value);
    if (v == null) el.value = hhmm(away[key]);
    else {
      setAway({ [key]: v });
      el.value = hhmm(v);
    }
  }
  const DAYS = [1, 2, 3, 4, 5, 6, 7];
  const dayName = (d: number) => new Date(2024, 0, d).toLocaleDateString(lang === "fr" ? "fr-FR" : "en-GB", { weekday: "short" });
  function setAway(patch: Partial<typeof away>) {
    away = { ...away, ...patch };
    pro.setAway(away);
  }
  let awayNow = $derived(pro.isAway(away));

  const stateLabel = (s: string) => ({ waiting: t("Waiting"), sending: t("Sending…"), sent: t("Sent"), failed: t("Failed to send") })[s] ?? s;
</script>

<h2>{t("Tools")}</h2>

<!-- Folders -->
<div class="section-title head"><span>{t("Folders")}</span><button class="link" onclick={() => (app.modal = { name: "folder-edit", arg: { name: "" } })}>+ {t("New folder")}</button></div>
<div class="group">
  {#each pro.folders as f, i (f.name)}
    <div class="row">
      <span class="badge" style:background={f.color}>{f.emoji}</span>
      <span class="grow">{f.name}<br /><span class="sub">{t("%1 chats", pro.members(f.name, [...app.rooms, ...app.archived]).length)}</span></span>
      <button class="icon" aria-label={t("Up")} disabled={i === 0} onclick={() => pro.moveFolder(f.name, -1)}><CaretUp size={14} /></button>
      <button class="icon" aria-label={t("Down")} disabled={i === pro.folders.length - 1} onclick={() => pro.moveFolder(f.name, 1)}><CaretDown size={14} /></button>
      <button class="btn small" onclick={() => (app.modal = { name: "folder-edit", arg: { name: f.name } })}>{t("Edit")}</button>
      <button class="btn small" onclick={() => (app.modal = { name: "broadcast", arg: { folder: f.name } })}>{t("Message")}</button>
    </div>
  {:else}
    <div class="row"><span class="sub">{t("Folders gather chats of every network: by hand, or by themselves from a network, a kind of chat or words in the name.")}</span></div>
  {/each}
</div>

<!-- Quick replies -->
<div class="section-title head"><span>{t("Quick replies")}</span><button class="link" onclick={() => (editing = { was: "", r: { shortcut: "", text: "" } })}>+ {t("New reply")}</button></div>
<div class="group">
  {#each pro.replies as r (r.shortcut)}
    <div class="row">
      <span class="grow"><b>/{r.shortcut}</b><br /><span class="sub clamp">{r.text}</span></span>
      <button class="btn small" onclick={() => (editing = { was: r.shortcut, r: { ...r } })}>{t("Edit")}</button>
      <button class="btn small danger" onclick={() => pro.removeReply(r.shortcut)}>{t("Remove")}</button>
    </div>
  {:else}
    <div class="row"><span class="sub">{t("Type / then the shortcut in a chat to write the text kept here.")}</span></div>
  {/each}
  {#if editing}
    <div class="row col">
      <input class="field" placeholder={t("Shortcut (without /)")} bind:value={editing.r.shortcut} />
      <textarea class="field" rows="3" placeholder={t("Text. {first} is replaced by the person's first name.")} bind:value={editing.r.text}></textarea>
      {#if replyError}<span class="err">{replyError}</span>{/if}
      <div class="acts">
        <button class="btn" onclick={() => ((editing = null), (replyError = ""))}>{t("Cancel")}</button>
        <button class="btn primary" onclick={saveReply}>{t("Save")}</button>
      </div>
    </div>
  {/if}
</div>

<!-- Away message -->
<div class="section-title">{t("Away message")}</div>
<div class="group">
  <div class="row">
    <span class="grow">{t("Answer by itself when I'm away")}<br /><span class="sub">{t("Once per person and per half day, in chats with one person.")}{#if !app.premium.premium} · Premium{/if}</span></span>
    <Switch checked={away.on} onchange={(v) => setAway({ on: v })} />
  </div>
  <div class="row col">
    <textarea class="field" rows="3" placeholder={t("Hello {first}, I'm away and will answer as soon as I can.")} value={away.text} onchange={(e) => setAway({ text: e.currentTarget.value })}></textarea>
  </div>
  <div class="row">
    <span class="grow">{t("Working hours (no message then)")}</span>
    <input class="field time" inputmode="numeric" placeholder="09:00" value={hhmm(away.from)} onchange={(e) => setTime("from", e.currentTarget)} />
    <span>–</span>
    <input class="field time" inputmode="numeric" placeholder="18:00" value={hhmm(away.to)} onchange={(e) => setTime("to", e.currentTarget)} />
  </div>
  <div class="row wrap">
    {#each DAYS as d}
      <button class="chip" class:on={away.workDays.includes(d)} onclick={() => setAway({ workDays: away.workDays.includes(d) ? away.workDays.filter((x) => x !== d) : [...away.workDays, d] })}>{dayName(d)}</button>
    {/each}
  </div>
  <div class="row wrap">
    {#each app.connected as n (n.id)}
      <button class="chip" class:on={away.networks.includes(n.id)} onclick={() => setAway({ networks: away.networks.includes(n.id) ? away.networks.filter((x) => x !== n.id) : [...away.networks, n.id] })}>
        <NetworkGlyph network={n.id} size={13} />
        {networkName(n.id)}
      </button>
    {/each}
  </div>
  <div class="row">
    <span class="grow">{t("Only the chats of a folder")}</span>
    <Select value={away.folder} onchange={(folder) => setAway({ folder })} options={[{ value: "", label: t("All chats") }, ...pro.folders.map((f) => ({ value: f.name, label: `${f.emoji} ${f.name}` }))]} />
  </div>
  <div class="row"><span class="sub">{awayNow ? t("Right now you count as away.") : t("Right now you count as working: no message is sent.")}</span></div>
</div>

<!-- Reminders set on messages (the engine's list), each removable. -->
<div class="section-title">{t("Reminders")}</div>
<div class="group">
  {#if app.reminders.length === 0}
    <div class="row"><span class="grow sub">{t("No reminders. Right-click a message, then Remind me, to get one.")}</span></div>
  {/if}
  {#each app.reminders.slice().sort((a, b) => a.at - b.at) as r (r.id)}
    <div class="row">
      <span class="grow">
        <button class="linkish clamp" onclick={() => app.open(r.room)}>⏰ {r.text || r.name}</button>
        <span class="sub">{r.name} · {new Date(r.at).toLocaleString(lang === "fr" ? "fr-FR" : undefined, { dateStyle: "medium", timeStyle: "short" })}</span>
      </span>
      <button class="btn small danger" onclick={() => app.run(() => api.reminderRemove(r.id)).then(() => app.loadReminders())}>{t("Remove")}</button>
    </div>
  {/each}
</div>

<!-- Broadcasts -->
<div class="section-title head"><span>{t("Broadcasts")}</span><button class="link" onclick={() => (app.modal = { name: "broadcast", arg: {} })}>+ {t("New broadcast")}</button></div>
<div class="group">
  {#each pro.broadcasts as b (b.id)}
    {@const sent = b.targets.filter((x) => x.state === "sent").length}
    {@const failed = b.targets.filter((x) => x.state === "failed").length}
    {@const left = b.targets.filter((x) => x.state === "waiting" || x.state === "sending").length}
    {@const answered = pro.answered(b, app.rooms)}
    <details class="bc">
      <summary class="row">
        <span class="grow"><span class="clamp">{b.text}</span><span class="sub">{new Date(b.id).toLocaleString()} · {t("%1 sent", sent)}{failed ? " · " + t("%1 failed", failed) : ""}{left ? " · " + t("%1 left", left) : ""}{answered.size ? " · " + t("%1 answered", answered.size) : ""}</span></span>
        {#if pro.running === b.id}<button class="btn small" onclick={() => pro.stopBroadcast(b.id)}>{t("Stop")}</button>
        {:else if left}<button class="btn small" disabled={pro.running != null} onclick={() => pro.resume(b.id)}>{t("Resume")}</button>
        {:else if failed}<button class="btn small" disabled={pro.running != null} onclick={() => pro.retryBroadcast(b.id)}>{t("Retry")}</button>{/if}
        {#if pro.running !== b.id}<button class="btn small danger" onclick={() => pro.removeBroadcast(b.id)}>{t("Remove")}</button>{/if}
      </summary>
      {#each b.targets as x (x.roomId)}
        <button class="row target" onclick={() => app.open(x.roomId)}>
          <NetworkGlyph network={x.network} size={14} />
          <span class="grow ellipsis">{x.name}</span>
          <span class="sub" class:red={x.state === "failed"}>{answered.has(x.roomId) ? t("Answered") : stateLabel(x.state)}{x.error ? " · " + x.error : ""}</span>
        </button>
      {/each}
    </details>
  {:else}
    <div class="row"><span class="sub">{t("One message to many chats, each on its own: from a folder or chats you choose.")}</span></div>
  {/each}
</div>

<style>
  .head {
    display: flex;
    justify-content: space-between;
    align-items: center;
  }
  .link {
    color: var(--blue);
    font-weight: 600;
    text-transform: none;
    font-size: 12px;
  }
  .badge {
    width: 28px;
    height: 28px;
    border-radius: 8px;
    display: flex;
    align-items: center;
    justify-content: center;
    font-size: 15px;
    flex: none;
  }
  .row.col {
    flex-direction: column;
    align-items: stretch;
  }
  .row.wrap {
    flex-wrap: wrap;
    gap: 6px;
  }
  .acts {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }
  .icon {
    width: 26px;
    height: 26px;
    border-radius: 6px;
    display: flex;
    align-items: center;
    justify-content: center;
  }
  .icon:disabled {
    opacity: 0.3;
  }
  .btn.small {
    padding: 4px 10px;
    font-size: 12.5px;
  }
  .danger {
    color: var(--red);
  }
  .chip {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    padding: 4px 10px;
    border-radius: 14px;
    background: var(--fill);
    font-size: 12.5px;
  }
  .chip.on {
    background: var(--blue);
    color: #fff;
  }
  .time {
    width: 70px;
    text-align: center;
  }
  .group,
  .linkish {
    text-align: left;
    padding: 0;
  }
  .linkish:hover {
    text-decoration: underline;
  }
  .section-title {
    flex: none;
  }
  .clamp {
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
  }
  .err {
    color: var(--red);
    font-size: 12px;
  }
  .red {
    color: var(--red);
  }
  .bc summary {
    list-style: none;
    cursor: pointer;
  }
  .bc summary::-webkit-details-marker {
    display: none;
  }
  .target {
    width: 100%;
    text-align: left;
    padding-left: 28px;
  }
</style>
