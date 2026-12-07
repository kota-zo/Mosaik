<script lang="ts">
  // The dialogs of the phone's own tools: a folder's name, look, rule and chats (FolderEditor
  // and ChatPicker in Folders.kt), and one message to many chats (BroadcastScreens.kt).
  import Select from "../ui/Select.svelte";
  import type { Room } from "../engine/models";
  import { networkName } from "../engine/networks";
  import { t } from "../i18n";
  import { app } from "../state/app.svelte";
  import { BROADCAST_MAX, FOLDER_COLORS, pro, type FolderInfo } from "../state/pro.svelte";
  import { toast } from "../state/toast.svelte";
  import Avatar from "../ui/Avatar.svelte";
  import Modal from "../ui/Modal.svelte";
  import NetworkGlyph from "../ui/NetworkGlyph.svelte";
  import Segmented from "../ui/Segmented.svelte";
  import Switch from "../ui/Switch.svelte";

  let m = $derived(app.modal);
  const close = () => (app.modal = null);

  /** Chats that can be picked: every one but requests, archived ones too. */
  let pickable = $derived([...app.rooms, ...app.archived].filter((r) => !r.request).sort((a, b) => b.last_ts - a.last_ts));
  let pickQuery = $state("");
  let pickNet = $state("");
  const shown = (rs: Room[]) => {
    const q = pickQuery.trim().toLowerCase();
    return rs.filter((r) => (!pickNet || r.network === pickNet) && (!q || r.name.toLowerCase().includes(q))).slice(0, 300);
  };

  // ---- A folder ----

  let was = $state("");
  let f = $state<FolderInfo>({ name: "", emoji: "📁", color: FOLDER_COLORS[0], inBar: true, apart: false, networks: [], kind: "", words: "" });
  let chosen = $state<Set<string>>(new Set());
  let initial = new Set<string>();
  let folderError = $state("");

  $effect(() => {
    if (m?.name !== "folder-edit") return;
    const name: string = m.arg?.name ?? "";
    was = name;
    const cur = pro.folder(name);
    f = cur ? { ...cur, networks: [...cur.networks] } : { name: "", emoji: "📁", color: FOLDER_COLORS[pro.folders.length % FOLDER_COLORS.length], inBar: true, apart: false, networks: [], kind: "", words: "" };
    initial = new Set(cur ? pro.members(name, pickable).map((r) => r.id) : (m.arg?.rooms ?? []));
    chosen = new Set(initial);
    pickQuery = "";
    pickNet = "";
    folderError = "";
  });

  function toggle(set: Set<string>, id: string): Set<string> {
    const n = new Set(set);
    if (n.has(id)) n.delete(id);
    else n.add(id);
    return n;
  }

  function saveFolder() {
    if (!pro.saveFolder(was, f)) {
      folderError = f.name.trim() ? t("Another folder has that name.") : t("Give the folder a name.");
      return;
    }
    const name = f.name.trim();
    const added = [...chosen].filter((id) => !initial.has(id));
    const removed = [...initial].filter((id) => !chosen.has(id));
    if (added.length) pro.setInFolder(added, name, true);
    if (removed.length) pro.setInFolder(removed, name, false);
    close();
  }

  // ---- A broadcast ----

  let bText = $state("");
  let bFolder = $state("");
  let bChosen = $state<Set<string>>(new Set());
  $effect(() => {
    if (m?.name !== "broadcast") return;
    bFolder = m.arg?.folder ?? "";
    bChosen = new Set();
    bText = "";
    pickQuery = "";
    pickNet = "";
  });
  let bTargets = $derived(bFolder ? pro.members(bFolder, pickable) : pickable.filter((r) => bChosen.has(r.id)));

  function sendBroadcast() {
    const targets = bTargets.slice(0, BROADCAST_MAX).map((r) => ({ id: r.id, name: r.name, network: r.network }));
    if (!targets.length || !bText.trim()) return;
    pro.startBroadcast(bText.trim(), targets);
    toast(t("Sending to %1 chats, one after the other. Follow it in Settings › Broadcasts.", targets.length));
    close();
  }
</script>

{#snippet picker(set: Set<string>, onpick: (id: string) => void)}
  <div class="pick-head">
    <input class="field" placeholder={t("Search")} bind:value={pickQuery} />
    <Select bind:value={pickNet} label={t("Network")} options={[{ value: "", label: t("All") }, ...app.connected.map((n) => ({ value: n.id, label: networkName(n.id) }))]} />
  </div>
  <div class="rooms">
    {#each shown(pickable) as r (r.id)}
      <label class="room">
        <input type="checkbox" checked={set.has(r.id)} onchange={() => onpick(r.id)} />
        <Avatar name={r.name} src={r.avatar} size={28} network={r.network} />
        <span class="ellipsis">{r.name}</span>
      </label>
    {/each}
  </div>
{/snippet}

{#if m?.name === "folder-edit"}
  <Modal onclose={close} title={was ? t("Edit the folder") : t("New folder")} width={520}>
    <div class="form">
      <div class="row2">
        <input class="field emoji" maxlength="4" bind:value={f.emoji} aria-label={t("Emoji")} />
        <!-- svelte-ignore a11y_autofocus -->
        <input class="field grow" placeholder={t("Name")} bind:value={f.name} autofocus />
      </div>
      <div class="colors">
        {#each FOLDER_COLORS as c}
          <button class="color" class:on={f.color === c} style:background={c} aria-label={c} onclick={() => (f.color = c)}></button>
        {/each}
      </div>
      <div class="opt"><span class="grow">{t("Show in the filters over the chats")}</span><Switch bind:checked={f.inBar} /></div>
      <div class="opt"><span class="grow">{t("Keep its chats out of “All”")}</span><Switch bind:checked={f.apart} /></div>

      <div class="section-title">{t("Chats that go in by themselves")}</div>
      <div class="nets">
        {#each app.connected as n (n.id)}
          <button
            class="chip"
            class:on={f.networks.includes(n.id)}
            onclick={() => (f.networks = f.networks.includes(n.id) ? f.networks.filter((x) => x !== n.id) : [...f.networks, n.id])}
          >
            <NetworkGlyph network={n.id} size={14} />
            {networkName(n.id)}
          </button>
        {/each}
      </div>
      <Segmented
        value={f.kind}
        options={[
          { id: "", label: t("All chats") },
          { id: "dm", label: t("People") },
          { id: "group", label: t("Groups") },
        ]}
        onchange={(v) => (f.kind = v as FolderInfo["kind"])}
      />
      <input class="field" placeholder={t("Words in the chat's name, separated by commas")} bind:value={f.words} />

      <div class="section-title">{t("Chats in the folder")} · {chosen.size}</div>
      {@render picker(chosen, (id) => (chosen = toggle(chosen, id)))}
      {#if folderError}<p class="err">{folderError}</p>{/if}
    </div>
    {#snippet footer()}
      <button class="btn" onclick={close}>{t("Cancel")}</button>
      <button class="btn primary" onclick={saveFolder}>{t("Save")}</button>
    {/snippet}
  </Modal>
{:else if m?.name === "broadcast"}
  <Modal onclose={close} title={t("One message to many chats")} width={520}>
    <div class="form">
      <p class="small dim">{t("Each person gets it on their own, nobody sees the others. Mosaik sends them one after the other, with a pause, so the networks don't take it for spam.")}</p>
      <Select class="wide" bind:value={bFolder} options={[{ value: "", label: t("Chats I choose") }, ...pro.folders.map((fo) => ({ value: fo.name, label: `${fo.emoji} ${fo.name}` }))]} />
      {#if !bFolder}
        {@render picker(bChosen, (id) => (bChosen = toggle(bChosen, id)))}
      {:else}
        <p class="small">{t("%1 chats in this folder", bTargets.length)}</p>
      {/if}
      <textarea class="field area" rows="4" placeholder={t("Your message. {first} is replaced by each person's first name.")} bind:value={bText}></textarea>
      {#if bTargets.length > BROADCAST_MAX}<p class="small err">{t("%1 chats at most at once.", BROADCAST_MAX)}</p>{/if}
    </div>
    {#snippet footer()}
      <button class="btn" onclick={close}>{t("Cancel")}</button>
      <button class="btn primary" disabled={!bTargets.length || !bText.trim()} onclick={sendBroadcast}>{t("Send to %1 chats", Math.min(bTargets.length, BROADCAST_MAX))}</button>
    {/snippet}
  </Modal>
{/if}

<style>
  .form {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .row2,
  .pick-head {
    display: flex;
    gap: 8px;
  }
  .grow {
    flex: 1;
    min-width: 0;
  }
  .emoji {
    width: 56px;
    text-align: center;
    font-size: 18px;
  }
  .colors {
    display: flex;
    gap: 8px;
  }
  .color {
    width: 24px;
    height: 24px;
    border-radius: 50%;
    border: 2px solid transparent;
  }
  .color.on {
    border-color: var(--text);
  }
  .opt {
    display: flex;
    align-items: center;
    gap: 10px;
    font-size: 13.5px;
  }
  .section-title {
    font-size: 11.5px;
    font-weight: 600;
    text-transform: uppercase;
    color: var(--text-2);
    margin-top: 6px;
  }
  .nets {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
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
  .rooms {
    display: flex;
    flex-direction: column;
    max-height: 260px;
    overflow-y: auto;
    border-radius: 10px;
    background: var(--fill);
    padding: 4px;
  }
  .room {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 5px 6px;
    border-radius: 8px;
    font-size: 13px;
  }
  .room:hover {
    background: var(--hover);
  }
  .area {
    resize: vertical;
  }
  .small {
    font-size: 12px;
    margin: 0;
  }
  .dim {
    color: var(--text-2);
  }
  .err {
    color: var(--red);
    font-size: 12px;
    margin: 0;
  }
</style>
