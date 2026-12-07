<script lang="ts">
  // Focus modes: the list (each switched on or off by hand), and the editor (name, icon, the
  // chats allowed through, calls, groups, a schedule).
  import { t, tk } from "../i18n";
  import { app } from "../state/app.svelte";
  import { focus, FOCUS_EMOJIS, periodEnd, type FocusMode } from "../state/focus.svelte";
  import Avatar from "../ui/Avatar.svelte";
  import Modal from "../ui/Modal.svelte";
  import Switch from "../ui/Switch.svelte";
  import Plus from "phosphor-svelte/lib/Plus";
  import PencilSimple from "phosphor-svelte/lib/PencilSimple";
  import X from "phosphor-svelte/lib/X";

  let editing = $state<FocusMode | null>(null);
  let chatQuery = $state("");

  const DAYS = [
    [1, tk("Mon")],
    [2, tk("Tue")],
    [3, tk("Wed")],
    [4, tk("Thu")],
    [5, tk("Fri")],
    [6, tk("Sat")],
    [7, tk("Sun")],
  ] as const;

  const hhmm = (min: number) => `${String(Math.floor(min / 60)).padStart(2, "0")}:${String(min % 60).padStart(2, "0")}`;
  const minutes = (s: string) => {
    const [h, m] = s.split(":").map(Number);
    return (h || 0) * 60 + (m || 0);
  };

  function blank(): FocusMode {
    return { id: focus.newId(), name: "", emoji: "🎯", allowed: [], calls: true, groups: false, schedule: false, days: [1, 2, 3, 4, 5], from: 9 * 60, to: 18 * 60 };
  }

  function describe(m: FocusMode): string {
    const parts: string[] = [];
    parts.push(m.allowed.length === 0 ? t("Nobody gets through") : m.allowed.length === 1 ? t("1 chat gets through") : t("%1 chats get through", String(m.allowed.length)));
    if (m.schedule) {
      const days = m.days.length === 7 ? t("Every day") : m.days.map((d) => t(DAYS[d - 1][1])).join(" ");
      parts.push(`${days} · ${m.from === m.to ? t("all day") : `${hhmm(m.from)}–${hhmm(m.to)}`}`);
    }
    return parts.join(" · ");
  }

  let candidates = $derived(
    app.rooms
      .filter((r) => !chatQuery.trim() || r.name.toLowerCase().includes(chatQuery.trim().toLowerCase()))
      .slice()
      .sort((a, b) => Number(editing?.allowed.includes(b.id)) - Number(editing?.allowed.includes(a.id)) || (b.last_ts ?? 0) - (a.last_ts ?? 0))
      .slice(0, 60),
  );

  function save() {
    const m = editing;
    if (!m || !m.name.trim()) return;
    focus.put({ ...m, name: m.name.trim(), allowed: [...m.allowed], days: [...m.days].sort() });
    editing = null;
  }
</script>

<p class="note dim">{t("While a focus mode is on, notifications stay quiet, except from the chats you let through. Messages still arrive in the inbox.")}</p>

{#if focus.active}
  {@const a = focus.active}
  {@const end = focus.onByHand === a.id ? null : periodEnd(a)}
  <div class="now">
    <span class="big">{a.emoji}</span>
    <div class="grow">
      <b>{t("%1 is on", a.name)}</b>
      <span class="sub">{end ? t("Until %1", hhmm(new Date(end).getHours() * 60 + new Date(end).getMinutes())) : t("Until you turn it off")}</span>
    </div>
    <button class="btn" onclick={() => focus.set(a.id, false)}>{t("Turn off")}</button>
  </div>
{/if}

<div class="group">
  {#each focus.modes as m (m.id)}
    <div class="row">
      <span class="emoji">{m.emoji}</span>
      <span class="grow">{m.name}<span class="sub">{describe(m)}</span></span>
      <button class="icon-btn" aria-label={t("Edit")} onclick={() => (editing = JSON.parse(JSON.stringify(m)))}><PencilSimple size={16} /></button>
      <Switch checked={focus.active?.id === m.id} onchange={(v) => focus.set(m.id, v)} />
    </div>
  {/each}
  <button class="row clickable add" onclick={() => (editing = blank())}><Plus size={16} weight="bold" /> {t("New focus mode")}</button>
</div>

{#if editing}
  {@const m = editing}
  <Modal onclose={() => (editing = null)} width={560} title={focus.modes.some((x) => x.id === m.id) ? t("Edit the focus mode") : t("New focus mode")}>
    <div class="editor">
      <div class="namerow">
        <input class="field" placeholder={t("Name (Work, Home, Sleep…)")} bind:value={m.name} maxlength="30" />
      </div>
      <div class="emojis">
        {#each FOCUS_EMOJIS as e (e)}
          <button class="em" class:on={m.emoji === e} onclick={() => (m.emoji = e)}>{e}</button>
        {/each}
      </div>

      <div class="section-title">{t("Who gets through")}</div>
      <div class="group">
        <div class="row"><span class="grow">{t("Groups notify as usual")}</span><Switch bind:checked={m.groups} /></div>
        <div class="row"><span class="grow">{t("Calls from these chats ring")}</span><Switch bind:checked={m.calls} /></div>
      </div>
      <input class="field" placeholder={t("Search chats")} bind:value={chatQuery} />
      <div class="chats">
        {#each candidates as r (r.id)}
          <label class="chat">
            <Avatar name={r.name} src={r.avatar} size={28} network={r.network} />
            <span class="grow ellipsis">{r.name}</span>
            <input
              type="checkbox"
              checked={m.allowed.includes(r.id)}
              onchange={(e) => (m.allowed = (e.currentTarget as HTMLInputElement).checked ? [...m.allowed, r.id] : m.allowed.filter((x) => x !== r.id))}
            />
          </label>
        {/each}
      </div>

      <div class="section-title">{t("Schedule")}</div>
      <div class="group">
        <div class="row"><span class="grow">{t("Turn on by itself")}</span><Switch bind:checked={m.schedule} /></div>
        {#if m.schedule}
          <div class="row days">
            {#each DAYS as [d, label] (d)}
              <button class="day" class:on={m.days.includes(d)} onclick={() => (m.days = m.days.includes(d) ? m.days.filter((x) => x !== d) : [...m.days, d])}>{t(label)}</button>
            {/each}
          </div>
          <div class="row">
            <span class="grow">{t("From")}</span>
            <input class="field time" type="time" value={hhmm(m.from)} onchange={(e) => (m.from = minutes((e.currentTarget as HTMLInputElement).value))} />
            <span>{t("to")}</span>
            <input class="field time" type="time" value={hhmm(m.to)} onchange={(e) => (m.to = minutes((e.currentTarget as HTMLInputElement).value))} />
          </div>
        {/if}
      </div>

      <div class="actions">
        {#if focus.modes.some((x) => x.id === m.id)}
          <button
            class="btn danger"
            onclick={() => {
              focus.remove(m.id);
              editing = null;
            }}><X size={14} /> {t("Delete")}</button
          >
        {/if}
        <span class="sp"></span>
        <button class="btn" onclick={() => (editing = null)}>{t("Cancel")}</button>
        <button class="btn primary" disabled={!m.name.trim()} onclick={save}>{t("Save")}</button>
      </div>
    </div>
  </Modal>
{/if}

<style>
  .note {
    margin: 0 0 4px;
  }
  .now {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 12px 14px;
    border-radius: 14px;
    background: color-mix(in srgb, var(--indigo) 16%, var(--card));
    border: 0.5px solid color-mix(in srgb, var(--indigo) 40%, transparent);
  }
  .big {
    font-size: 26px;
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
  .emoji {
    font-size: 20px;
    width: 26px;
    text-align: center;
  }
  .add {
    color: var(--blue);
    gap: 8px;
    width: 100%;
  }
  .editor {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .emojis {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .em {
    width: 36px;
    height: 36px;
    border-radius: 10px;
    font-size: 19px;
    background: var(--fill);
  }
  .em.on {
    outline: 2px solid var(--blue);
    background: color-mix(in srgb, var(--blue) 14%, transparent);
  }
  .chats {
    max-height: 210px;
    overflow-y: auto;
    border-radius: 12px;
    background: var(--fill);
    padding: 4px;
  }
  .chat {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 5px 8px;
    border-radius: 8px;
    cursor: pointer;
  }
  .chat:hover {
    background: var(--hover);
  }
  .chat .grow {
    display: block;
  }
  input[type="checkbox"] {
    width: 17px;
    height: 17px;
    accent-color: var(--blue);
  }
  .days {
    gap: 6px;
    flex-wrap: wrap;
  }
  .day {
    padding: 5px 10px;
    border-radius: 99px;
    background: var(--fill);
    font-size: 12px;
  }
  .day.on {
    background: var(--blue);
    color: #fff;
  }
  .time {
    width: 110px;
  }
  .actions {
    display: flex;
    gap: 8px;
    align-items: center;
    margin-top: 6px;
  }
  .sp {
    flex: 1;
  }
</style>
