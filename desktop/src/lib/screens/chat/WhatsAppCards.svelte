<script lang="ts" module>
  import type { Message } from "../../engine/models";

  /** Whether a message is one of WhatsApp's cards (shown by this component instead of its text). */
  export const isWaCard = (m: Message) =>
    !!(m.content?.["com.omnichat.contacts"] || m.content?.["com.omnichat.event"] || m.content?.["com.omnichat.wa_invite"] || m.content?.["com.omnichat.wa_answers"]?.length);

  const LINK = /https?:\/\/chat\.whatsapp\.com\/[A-Za-z0-9]{10,}/;
  /** A WhatsApp text carrying a group's invite link. */
  export const inviteLinkOf = (m: Message) => LINK.exec(m.content?.body ?? "")?.[0] ?? "";
</script>

<script lang="ts">
  // WhatsApp's cards (WhatsAppCards.kt): a contact (or several), an event, an invitation to a
  // group; and the "Join group" button under a text with a group's invite link.
  import { api } from "../../engine/models";
  import { parse } from "../../engine/transport";
  import { webHref } from "../../util/links";
  import { fullDate, t } from "../../i18n";
  import { app } from "../../state/app.svelte";
  import { toast } from "../../state/toast.svelte";
  import Avatar from "../../ui/Avatar.svelte";

  let { msg, roomId, linkOnly = false }: { msg: Message; roomId: string; linkOnly?: boolean } = $props();

  let c = $derived(msg.content ?? {});
  let busy = $state(false);

  function joined(raw: string | undefined) {
    const r = parse<any>(raw ?? "", {});
    if (r.pending) toast(t("An admin has to approve your request"));
    if (r.room_id) app.open(r.room_id);
  }
  async function join(link = "") {
    if (busy) return;
    busy = true;
    joined(await app.run(() => (link ? api.waJoinLink(roomId, link) : api.waJoinInvite(roomId, msg.id))));
    busy = false;
  }
  // An event's answer ("going", "maybe", "not_going"), as WhatsApp's card offers it.
  let mine = $state<string | null>(null);
  async function answer(a: string) {
    const r = await app.run(() => api.whatsappAnswerEvent(roomId, msg.id, a));
    if (r !== undefined) mine = a;
  }
  // A business message's answer (one of its buttons or list rows).
  let sent = $state(-1);
  async function reply(i: number) {
    if (sent >= 0) return;
    const r = await app.run(() => api.whatsappAnswerBusiness(roomId, msg.id, i));
    if (r !== undefined) sent = i;
  }
  async function message(wa: string) {
    const room = app.rooms.find((r) => r.id === roomId);
    const id = await app.run(() => api.startChatAs("whatsapp", room?.login_id ?? "", "+" + wa));
    if (id) app.open(id);
  }
</script>

{#if linkOnly}
  {@const link = inviteLinkOf(msg)}
  {#if link}<button class="act solo" disabled={busy} onclick={() => join(link)}>{busy ? t("Joining…") : t("Join group")}</button>{/if}
{:else if c["com.omnichat.contacts"]}
  {#each c["com.omnichat.contacts"] as card, i (i)}
    {@const phones = (card.phones ?? []) as any[]}
    {@const wa = phones.map((p) => p.wa).find(Boolean)}
    <div class="card">
      <div class="head">
        <Avatar name={card.name || "?"} size={40} />
        <div class="col">
          <b class="ellipsis">{card.name || t("Contact")}</b>
          {#if card.org}<span class="small">{card.org}</span>{/if}
          {#each phones as p}<span class="small">{p.number}</span>{/each}
          {#each card.emails ?? [] as e}{#if e}<span class="small">{e}</span>{/if}{/each}
        </div>
      </div>
      <div class="acts">
        {#if wa}<button class="act" onclick={() => message(wa)}>{t("Message")}</button>{/if}
        {#if phones[0]?.number}<button class="act" onclick={() => navigator.clipboard.writeText(phones[0].number).then(() => toast(t("Copied")))}>{t("Copy the number")}</button>{/if}
      </div>
    </div>
  {/each}
{:else if c["com.omnichat.event"]}
  {@const e = c["com.omnichat.event"]}
  <div class="card">
    <b>📅 {e.name || t("Event")}</b>
    {#if e.canceled}<span class="small red">{t("Canceled")}</span>{/if}
    {#if e.start}<span class="small">{fullDate(e.start)}{e.end > e.start ? " – " + fullDate(e.end) : ""}</span>{/if}
    {#if e.place}<span class="small">📍 {e.place}</span>{/if}
    {#if e.description}<span class="small">{e.description}</span>{/if}
    {#if e.counts}
      {@const parts = [e.counts.going ? t("%1 going", e.counts.going) : "", e.counts.maybe ? t("%1 maybe", e.counts.maybe) : "", e.counts.not_going ? t("%1 not going", e.counts.not_going) : ""].filter(Boolean)}
      {#if parts.length}<span class="small">{parts.join(" · ")}</span>{/if}
    {/if}
    {#if !e.canceled}
      {@const chosen = mine ?? e.mine ?? ""}
      <div class="acts">
        {#each [["going", t("Going")], ["maybe", t("Maybe")], ["not_going", t("Not going")]] as [k, label] (k)}
          <button class="act" onclick={() => answer(k)}>{chosen === k ? "✓ " : ""}{label}</button>
        {/each}
      </div>
    {/if}
    {#if webHref(e.join_link)}<a class="act" href={webHref(e.join_link)} target="_blank" rel="noreferrer">{t("Join the call")}</a>{/if}
  </div>
{:else if c["com.omnichat.wa_answers"]?.length}
  <div class="card">
    <span>{c.body}</span>
    {#each c["com.omnichat.wa_answers"] as a, i (i)}
      <button class="act" disabled={sent >= 0} onclick={() => reply(i)}>{a.label}{sent === i ? " ✓" : ""}</button>
      {#if a.description}<span class="small">{a.description}</span>{/if}
    {/each}
  </div>
{:else if c["com.omnichat.wa_invite"]}
  {@const inv = c["com.omnichat.wa_invite"]}
  {@const expired = inv.expiration > 0 && inv.expiration * 1000 < Date.now()}
  <div class="card">
    <div class="head">
      <Avatar name={inv.name || "?"} src={inv.thumb ?? ""} size={40} />
      <div class="col">
        <b class="ellipsis">{inv.name || t("WhatsApp group")}</b>
        <span class="small">{t("Invitation to join the group")}</span>
      </div>
    </div>
    {#if inv.caption}<span class="small">{inv.caption}</span>{/if}
    {#if !msg.mine}
      {#if expired}<span class="small">{t("This invitation has expired")}</span>{:else}<button class="act" disabled={busy} onclick={() => join()}>{busy ? t("Joining…") : t("Join group")}</button>{/if}
    {/if}
  </div>
{/if}

<style>
  .card {
    display: flex;
    flex-direction: column;
    gap: 4px;
    min-width: 220px;
    max-width: 290px;
    margin: 4px;
    padding: 10px;
    border-radius: 12px;
    background: color-mix(in srgb, currentColor 8%, transparent);
  }
  .head {
    display: flex;
    gap: 10px;
    align-items: center;
  }
  .col {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  .small {
    font-size: 12px;
    opacity: 0.85;
  }
  .red {
    color: var(--red);
  }
  .acts {
    display: flex;
    gap: 4px;
  }
  .act {
    align-self: flex-start;
    padding: 5px 8px;
    border-radius: 6px;
    font-weight: 600;
    font-size: 13px;
    color: var(--blue);
  }
  .act:hover {
    background: color-mix(in srgb, currentColor 8%, transparent);
  }
  .act.solo {
    margin: 0 6px 6px;
  }
</style>
