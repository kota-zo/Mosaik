<script lang="ts">
  // WhatsApp, as on the phone (WhatsAppCreate.kt): a new event (name, start, end, place,
  // description, or a call at that time), or an invite to one of the user's groups.
  import { api } from "../../engine/models";
  import { t } from "../../i18n";
  import { app } from "../../state/app.svelte";
  import Modal from "../../ui/Modal.svelte";

  let { kind, roomId, onclose }: { kind: "event" | "invite"; roomId: string; onclose: () => void } = $props();

  // ---- Event ----
  const pad = (n: number) => String(n).padStart(2, "0");
  const local = (d: Date) => `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}`;
  // An hour from now, on the hour, as WhatsApp proposes.
  const next = new Date();
  next.setHours(next.getHours() + 1, 0, 0, 0);
  let name = $state("");
  let start = $state(local(next));
  let end = $state("");
  let place = $state("");
  let description = $state("");
  let call = $state(false);
  const ms = (v: string) => (v ? new Date(v).getTime() : 0);
  async function sendEvent() {
    if (!name.trim()) return;
    const e = ms(end) > ms(start) ? ms(end) : 0;
    const r = await app.run(() => api.whatsappSendEvent(roomId, name.trim(), description.trim(), ms(start), e, place.trim(), call));
    if (r !== undefined) onclose();
  }

  // ---- Group invite ----
  const room = $derived(app.rooms.find((r) => r.id === roomId));
  const groups = $derived(app.rooms.filter((r) => r.network === "whatsapp" && !r.is_dm && r.name && (!room?.login_id || r.login_id === room.login_id)));
  async function invite(groupId: string) {
    const r = await app.run(() => api.whatsappSendGroupInvite(roomId, groupId));
    if (r !== undefined) onclose();
  }
</script>

{#if kind === "event"}
  <Modal {onclose} title={t("New event")} width={420}>
    <div class="form">
      <input class="field" placeholder={t("Event name")} maxlength="100" bind:value={name} />
      <label class="lab">{t("Starts")} <input class="field" type="datetime-local" bind:value={start} /></label>
      <label class="lab">{t("Ends")} <input class="field" type="datetime-local" bind:value={end} /></label>
      <input class="field" placeholder={t("Place")} maxlength="200" bind:value={place} />
      <textarea class="field" rows="3" placeholder={t("Description")} bind:value={description}></textarea>
      <label class="check"><input type="checkbox" bind:checked={call} /> {t("WhatsApp call at that time")}</label>
    </div>
    {#snippet footer()}
      <button class="btn" onclick={onclose}>{t("Cancel")}</button>
      <button class="btn primary" disabled={!name.trim()} onclick={sendEvent}>{t("Send")}</button>
    {/snippet}
  </Modal>
{:else}
  <Modal {onclose} title={t("Invite to a group")} width={420}>
    <p class="dim">{t("They get the group's invite card, and join it from there.")}</p>
    <div class="list">
      {#each groups as g (g.id)}
        <button class="row" onclick={() => invite(g.id)}>{g.name}</button>
      {:else}
        <p class="dim">{t("No group here.")}</p>
      {/each}
    </div>
  </Modal>
{/if}

<style>
  .form {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .lab,
  .check {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 13px;
  }
  .lab .field {
    flex: 1;
  }
  .list {
    display: flex;
    flex-direction: column;
    max-height: 360px;
    overflow: auto;
  }
  .row {
    text-align: left;
    padding: 10px 12px;
    border: 0;
    border-radius: 8px;
    background: transparent;
    color: inherit;
    cursor: pointer;
  }
  .row:hover {
    background: var(--hover, rgba(127, 127, 127, 0.15));
  }
  .dim {
    opacity: 0.7;
    font-size: 13px;
  }
</style>
