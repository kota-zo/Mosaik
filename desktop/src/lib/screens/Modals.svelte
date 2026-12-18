<script lang="ts">
  import Select from "../ui/Select.svelte";
  import { api, capabilities, contactOf, scheduled as loadScheduled, type Caps, type Contact, type ScheduledMessage } from "../engine/models";
  import { toast } from "../state/toast.svelte";
  import Segmented from "../ui/Segmented.svelte";
  import { localBlobSrc, mediaSrc, networkName } from "../engine/networks";
  import { parse, pickFile, tempFile } from "../engine/transport";
  import { fullDate, t } from "../i18n";
  import { app } from "../state/app.svelte";
  import Avatar from "../ui/Avatar.svelte";
  import Modal from "../ui/Modal.svelte";
  import PollCreate from "./chat/PollCreate.svelte";
  import WhatsAppCreate from "./chat/WhatsAppCreate.svelte";
  import NetworkGlyph from "../ui/NetworkGlyph.svelte";
  import Spinner from "../ui/Spinner.svelte";
  import MagnifyingGlass from "phosphor-svelte/lib/MagnifyingGlass";
  import Trash from "phosphor-svelte/lib/Trash";
  import { openMenu } from "../ui/menu.svelte";

  let m = $derived(app.modal);
  const close = () => (app.modal = null);

  // ---- New chat: someone, a group, or a WhatsApp group's invite link ----
  let ncNetwork = $state("");
  let ncLogin = $state("");
  let ncQuery = $state("");
  let ncResults = $state<Contact[]>([]);
  let ncLoading = $state(false);
  let ncGroup = $state(false);
  let ncPicked = $state<Contact[]>([]);
  let ncGroupName = $state("");
  let ncTimer: ReturnType<typeof setTimeout>;
  let ncLogins = $derived(app.networks.find((n) => n.id === ncNetwork)?.logins ?? []);
  let ncCaps = $state<Caps>({});
  let ncInvite = $derived(/https:\/\/chat\.whatsapp\.com\/[A-Za-z0-9]+/.exec(ncQuery)?.[0] ?? "");
  $effect(() => {
    if (m?.name === "new-chat" && !ncNetwork) ncNetwork = app.connected[0]?.id ?? "";
  });
  $effect(() => {
    const net = ncNetwork;
    ncLogin = "";
    ncGroup = false;
    ncPicked = [];
    if (net) capabilities(net).then((c) => (ncCaps = c));
  });
  $effect(() => {
    if (m?.name !== "new-chat" || !ncNetwork) return;
    const q = ncQuery.trim();
    const net = ncNetwork;
    const login = ncLogin;
    clearTimeout(ncTimer);
    ncTimer = setTimeout(async () => {
      ncLoading = true;
      const list = q.length >= 2 ? await api.searchUsersAs(net, login, q).catch(() => "[]") : await api.contactsAs(net, login).catch(() => "[]");
      ncResults = parse<any[]>(list, []).map(contactOf);
      if (q && q.length < 2) ncResults = ncResults.filter((c) => c.name.toLowerCase().includes(q.toLowerCase()));
      ncLoading = false;
    }, 250);
  });
  async function startWith(c: Contact | null) {
    if (ncGroup && c) {
      ncPicked = ncPicked.some((x) => x.id === c.id) ? ncPicked.filter((x) => x.id !== c.id) : [...ncPicked, c];
      return;
    }
    const room = c?.dm_room || (await app.run(() => api.startChatAs(ncNetwork, ncLogin, c ? c.id : ncQuery.trim())));
    if (room) {
      close();
      ncQuery = "";
      app.open(room);
    }
  }
  async function createGroup() {
    if (!ncGroupName.trim() || !ncPicked.length) return;
    const room = await app.run(() => api.createGroupAs(ncNetwork, ncLogin, ncGroupName.trim(), JSON.stringify(ncPicked.map((c) => c.id))));
    if (room) {
      close();
      ncGroupName = "";
      ncPicked = [];
      ncGroup = false;
      app.open(room);
    }
  }
  async function joinInvite() {
    const via = app.rooms.find((r) => r.network === "whatsapp" && (!ncLogin || r.login_id === ncLogin));
    if (!via) return;
    const r = parse<any>((await app.run(() => api.waJoinLink(via.id, ncInvite))) ?? "", {});
    if (r.pending) toast(t("An admin has to approve your request"));
    if (r.room_id) {
      close();
      ncQuery = "";
      app.open(r.room_id);
    }
  }

  // ---- Forward ----
  let fwQuery = $state("");
  let fwTargets = $derived(
    app.rooms.filter((r) => !r.server || r.mention_unread >= 0).filter((r) => !fwQuery || r.name.toLowerCase().includes(fwQuery.toLowerCase())).slice(0, 60),
  );
  async function forwardTo(roomId: string) {
    const ok = await app.run(() => api.forwardMessage(m!.arg.eventId, roomId), "✓");
    if (ok !== undefined) close();
  }

  // ---- Schedule ----
  let schText = $state("");
  let schAt = $state("");
  $effect(() => {
    if (m?.name === "schedule") {
      schText = m.arg.text ?? "";
      const d = new Date(Date.now() + 3600_000);
      d.setSeconds(0, 0);
      schAt = new Date(d.getTime() - d.getTimezoneOffset() * 60000).toISOString().slice(0, 16);
    }
  });
  async function schedule() {
    const at = new Date(schAt).getTime();
    if (!schText.trim() || !(at > Date.now())) return;
    const ok = await app.run(() => api.scheduleMessage(m!.arg.roomId, schText.trim(), "", "", at), "✓");
    if (ok !== undefined) close();
  }
  let schList = $state<ScheduledMessage[]>([]);
  $effect(() => {
    if (m?.name === "scheduled") loadScheduled(m.arg.roomId ?? "").then((l) => (schList = l));
  });

  let schEdit = $state<{ id: number; text: string; at: string } | null>(null);
  function editScheduled(x: ScheduledMessage) {
    const d = new Date(x.send_at);
    schEdit = { id: x.id, text: x.body, at: new Date(d.getTime() - d.getTimezoneOffset() * 60000).toISOString().slice(0, 16) };
  }
  async function saveScheduled() {
    const e = schEdit;
    if (!e) return;
    const at = new Date(e.at).getTime();
    if (!(at > Date.now())) return;
    const ok = await app.run(() => api.editScheduled(e.id, e.text, at), "✓");
    if (ok !== undefined) {
      schEdit = null;
      schList = await loadScheduled(m?.arg.roomId ?? "");
    }
  }

  // ---- Stickers ----
  let packs = $state<any[]>([]);
  let recent = $state<string[]>([]);
  $effect(() => {
    if (m?.name !== "stickers") return;
    api.stickerPacks().then((s) => (packs = parse(s, [])));
    api.recentStickers(24).then((s) => (recent = parse<any[]>(s, []).map((x) => x.url).filter(Boolean)));
  });
  function reloadStickers() {
    api.stickerPacks().then((s) => (packs = parse(s, [])));
  }
  /** A picture made into a sticker: fitted in 512 × 512 (transparent around), as a PNG. */
  async function makeSticker() {
    const f = await pickFile({ name: "Image", extensions: ["png", "jpg", "jpeg", "webp", "gif"] });
    if (!f) return;
    const img = new Image();
    img.src = await localBlobSrc(f);
    await img.decode().catch(() => {});
    const c = document.createElement("canvas");
    c.width = c.height = 512;
    const k = Math.min(512 / img.naturalWidth, 512 / img.naturalHeight);
    const w = img.naturalWidth * k;
    const h = img.naturalHeight * k;
    c.getContext("2d")!.drawImage(img, (512 - w) / 2, (512 - h) / 2, w, h);
    const blob: Blob = await new Promise((ok) => c.toBlob((b) => ok(b!), "image/png"));
    URL.revokeObjectURL(img.src);
    const path = await tempFile("sticker.png", blob);
    const emoji = prompt(t("An emoji for this sticker"), "🙂") || "🙂";
    await app.run(() => api.addMySticker(path, emoji), t("Sticker added"));
    reloadStickers();
  }
  function stickerMenu(e: MouseEvent, packId: string, url: string) {
    e.preventDefault();
    openMenu(e, [
      { label: t("Remove this sticker"), danger: true, action: () => app.run(() => api.removeSticker(packId, url)).then(reloadStickers) },
      { label: t("Remove the whole pack"), danger: true, action: () => confirm(t("Remove this pack?")) && app.run(() => api.removeSticker(packId, "")).then(reloadStickers) },
    ]);
  }
  async function sendSticker(url: string) {
    const path = await app.run(() => api.mediaPath(url));
    if (path) {
      await app.run(() => api.sendSticker(m!.arg.roomId, path));
      close();
    }
  }

  // ---- Message info ----
  let info = $state<any>(null);
  $effect(() => {
    if (m?.name === "message-info") {
      info = null;
      api.messageInfo(m.arg.roomId, m.arg.msg.id).then((s) => (info = parse(s, {}))).catch(() => (info = {}));
    }
  });

  // ---- Discord modal (a bot's form) ----
  let dcValues = $state<Record<string, string>>({});
  async function submitDiscord() {
    const ok = await app.run(() => api.discordSubmitModal(m!.arg.room, m!.arg.modal.custom_id ?? m!.arg.modal.id ?? "", JSON.stringify(dcValues)));
    if (ok !== undefined) close();
  }
</script>

{#snippet ncFooter()}
  <button class="btn" onclick={() => (ncGroup = false)}>{t("Cancel")}</button>
  <button class="btn primary" disabled={!ncGroupName.trim() || !ncPicked.length} onclick={createGroup}>{t("Create")} ({ncPicked.length})</button>
{/snippet}

{#if m?.name === "new-chat"}
  <Modal onclose={close} title={t("New chat")} width={460} footer={ncGroup ? ncFooter : undefined}>
    <div class="nets">
      {#each app.connected as n (n.id)}
        <button class="net" class:on={ncNetwork === n.id} onclick={() => (ncNetwork = n.id)} title={networkName(n.id)}>
          <NetworkGlyph network={n.id} size={26} />
        </button>
      {/each}
    </div>
    {#if ncLogins.length > 1}
      <Select class="wide" bind:value={ncLogin} options={[{ value: "", label: t("Default account") }, ...ncLogins.map((l) => ({ value: l.id, label: l.name || l.id }))]} />
    {/if}
    {#if ncCaps.create_group}
      <Segmented
        bind:value={() => (ncGroup ? "group" : "one"), (v) => (ncGroup = v === "group")}
        options={[
          { id: "one", label: t("Someone") },
          { id: "group", label: t("New group") },
        ]}
      />
    {/if}
    {#if ncGroup}
      <input class="field" placeholder={t("Group name")} bind:value={ncGroupName} />
      {#if ncPicked.length}
        <div class="picked">
          {#each ncPicked as c (c.id)}<button class="chip on" onclick={() => startWith(c)}>{c.name || c.id} ✕</button>{/each}
        </div>
      {/if}
    {/if}
    <div class="search">
      <MagnifyingGlass size={14} />
      <input placeholder={ncNetwork === "whatsapp" ? t("Phone number, name or invite link") : t("Phone number, username or email")} bind:value={ncQuery} />
    </div>
    <div class="results">
      {#if ncInvite}
        <button class="row clickable person" onclick={joinInvite}><span class="grow">{t("Join the group")} → <b>{ncInvite}</b></span></button>
      {/if}
      {#if ncLoading}<div class="center"><Spinner /></div>{/if}
      {#each ncResults.slice(0, 80) as c (c.id)}
        <button class="row clickable person" class:sel={ncPicked.some((x) => x.id === c.id)} onclick={() => startWith(c)}>
          <Avatar name={c.name} src={c.avatar} size={34} />
          <span class="grow"><span class="ellipsis block">{c.name || c.id}</span><span class="sub">{c.identifiers[0] ?? ""}</span></span>
          {#if ncGroup}<input type="checkbox" checked={ncPicked.some((x) => x.id === c.id)} tabindex="-1" />{/if}
        </button>
      {/each}
      {#if ncQuery.trim() && !ncLoading && !ncGroup && !ncInvite}
        <button class="row clickable person" onclick={() => startWith(null)}>
          <span class="grow">{t("Start")} → <b>{ncQuery}</b></span>
        </button>
      {/if}
    </div>
  </Modal>
{:else if m?.name === "forward"}
  <Modal onclose={close} title={t("Forward")} width={420}>
    <div class="search"><MagnifyingGlass size={14} /><input placeholder={t("Search")} bind:value={fwQuery} /></div>
    <div class="results">
      {#each fwTargets as r (r.id)}
        <button class="row clickable person" onclick={() => forwardTo(r.id)}>
          <Avatar name={r.name} src={r.avatar} size={32} network={r.network} />
          <span class="grow ellipsis">{r.name}</span>
        </button>
      {/each}
    </div>
  </Modal>
{:else if m?.name === "delete-chat"}
  <Modal onclose={close} title={t("Delete chat")} width={380}>
    <p class="center-text">{m.arg.name}</p>
    {#snippet footer()}
      <button class="btn" onclick={close}>{t("Cancel")}</button>
      <button class="btn danger" onclick={() => app.run(() => api.deleteChat(m!.arg.id, false)).then(() => (close(), (app.selected = null)))}>{t("Delete for me")}</button>
      <button class="btn primary" style="background:var(--red)" onclick={() => app.run(() => api.deleteChat(m!.arg.id, true)).then(() => (close(), (app.selected = null)))}
        >{t("Delete for everyone")}</button
      >
    {/snippet}
  </Modal>
{:else if m?.name === "poll"}
  <PollCreate roomId={m.arg.roomId} network={m.arg.network ?? ""} limits={m.arg.limits ?? {}} onclose={close} />
{:else if m?.name === "wa-create"}
  <WhatsAppCreate roomId={m.arg.roomId} kind={m.arg.kind} onclose={close} />
{:else if m?.name === "schedule"}
  <Modal onclose={close} title={t("Schedule message")} width={420}>
    <div class="form">
      <textarea class="field" rows="4" bind:value={schText}></textarea>
      <label class="lab">{t("Send at")} <input class="field" type="datetime-local" bind:value={schAt} /></label>
    </div>
    {#snippet footer()}
      <button class="btn" onclick={close}>{t("Cancel")}</button>
      <button class="btn primary" onclick={schedule}>{t("Schedule")}</button>
    {/snippet}
  </Modal>
{:else if m?.name === "scheduled"}
  <Modal onclose={close} title={t("Scheduled messages")} width={460}>
    <div class="group">
      {#each schList as s (s.id)}
        <div class="row">
          {#if schEdit?.id === s.id}
            <span class="grow col-e">
              <textarea class="field" rows="2" bind:value={schEdit.text}></textarea>
              <input class="field" type="datetime-local" bind:value={schEdit.at} />
            </span>
            <button class="btn primary" onclick={saveScheduled}>{t("Save")}</button>
          {:else}
            <button class="grow left" disabled={s.state !== "waiting" || !!s.path} onclick={() => editScheduled(s)}><span class="block">{s.body || s.path}</span><span class="sub">{fullDate(s.send_at)} · {s.state}{s.error ? " · " + s.error : ""}</span></button>
          {/if}
          <button class="icon-btn" aria-label={t("Delete")} onclick={() => app.run(() => api.cancelScheduled(s.id)).then(() => (schList = schList.filter((x) => x.id !== s.id)))}><Trash size={15} /></button>
        </div>
      {:else}
        <div class="row dim">{t("Nothing here yet")}</div>
      {/each}
    </div>
  </Modal>
{:else if m?.name === "stickers"}
  <Modal onclose={close} title={t("Sticker packs")} width={520}>
    <button class="btn" onclick={makeSticker}>+ {t("Make a sticker from a picture")}</button>
    {#if recent.length}
      <div class="section-title">{t("Recent")}</div>
      <div class="stickers">{#each recent as u}<button onclick={() => sendSticker(u)}><img src={mediaSrc(u)} alt="" loading="lazy" /></button>{/each}</div>
    {/if}
    {#each packs as p (p.id)}
      <div class="section-title">{p.title} · {networkName(p.network)}</div>
      <div class="stickers">
        {#each p.stickers ?? [] as s}<button onclick={() => sendSticker(s.url)} oncontextmenu={(e) => stickerMenu(e, p.id, s.url)}><img src={mediaSrc(s.url)} alt="" loading="lazy" /></button>{/each}
      </div>
    {:else}
      {#if !recent.length}<p class="dim center-text">{t("Nothing here yet")}</p>{/if}
    {/each}
  </Modal>
{:else if m?.name === "message-info"}
  <Modal onclose={close} title={t("Info")} width={400}>
    <p class="dim center-text">{fullDate(m.arg.msg.ts)}</p>
    {#if !info}
      <div class="center"><Spinner /></div>
    {:else}
      <div class="group">
        {#each info.receipts ?? [] as r}
          <div class="row"><span class="grow">{r.name || r.user_id}</span><span class="sub">{r.kind} · {fullDate(r.ts)}</span></div>
        {:else}
          <div class="row dim">—</div>
        {/each}
      </div>
    {/if}
  </Modal>
{:else if m?.name === "view-once"}
  <Modal
    onclose={() => {
      api.viewOnceClosed(m!.arg.roomId, m!.arg.msg.id).catch(() => {});
      close();
    }}
    width={560}
  >
    {@const r = parse<any>(m.arg.result, {})}
    <div class="vo">
      {#if (m.arg.msg.content?.msgtype ?? "") === "m.video"}
        <!-- svelte-ignore a11y_media_has_caption -->
        <video src={mediaSrc("file:" + r.path)} autoplay controls></video>
      {:else}
        <img src={mediaSrc("file:" + r.path)} alt="" />
      {/if}
    </div>
  </Modal>
{:else if m?.name === "discord-modal"}
  <Modal onclose={close} title={m.arg.modal.title ?? "Discord"} width={440}>
    <div class="form">
      {#each m.arg.modal.components ?? m.arg.modal.fields ?? [] as f}
        {@const field = f.components?.[0] ?? f}
        <label class="lab">{field.label ?? field.custom_id}
          {#if field.style === 2}
            <textarea class="field" rows="4" placeholder={field.placeholder ?? ""} bind:value={dcValues[field.custom_id]}></textarea>
          {:else}
            <input class="field" placeholder={field.placeholder ?? ""} bind:value={dcValues[field.custom_id]} />
          {/if}
        </label>
      {/each}
    </div>
    {#snippet footer()}
      <button class="btn" onclick={close}>{t("Cancel")}</button>
      <button class="btn primary" onclick={submitDiscord}>{t("Send")}</button>
    {/snippet}
  </Modal>
{/if}

<style>
  .col-e {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .left {
    text-align: left;
  }
  .picked {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    margin: 8px 0;
  }
  .person.sel {
    background: var(--hover);
  }
  .nets {
    display: flex;
    gap: 8px;
    justify-content: center;
    margin-bottom: 12px;
    flex-wrap: wrap;
  }
  .net {
    padding: 4px;
    border-radius: 50%;
    opacity: 0.45;
    transition: opacity 0.15s, transform 0.15s;
  }
  .net.on {
    opacity: 1;
    transform: scale(1.1);
  }
  .search {
    display: flex;
    align-items: center;
    gap: 7px;
    padding: 0 12px;
    height: 34px;
    border-radius: 999px;
    background: var(--fill);
    color: var(--text-2);
    margin-bottom: 8px;
  }
  .search input {
    flex: 1;
    border: none;
    outline: none;
    background: none;
    color: var(--text);
  }
  .results {
    max-height: 50vh;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
  }
  .person {
    border-radius: 10px;
    text-align: left;
    width: 100%;
  }
  .block {
    display: block;
  }
  .center {
    display: flex;
    justify-content: center;
    padding: 14px;
  }
  .center-text {
    text-align: center;
  }
  .form {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .form .field {
    font-size: 13.5px;
    padding: 8px 11px;
  }
  .lab {
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: 12px;
    color: var(--text-2);
  }
  .stickers {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(72px, 1fr));
    gap: 6px;
  }
  .stickers button {
    aspect-ratio: 1;
    border-radius: 10px;
  }
  .stickers button:hover {
    background: var(--hover);
  }
  .stickers img {
    width: 100%;
    height: 100%;
    object-fit: contain;
  }
  .vo {
    display: flex;
    justify-content: center;
  }
  .vo img,
  .vo video {
    max-width: 100%;
    max-height: 70vh;
    border-radius: 12px;
  }
  .grow {
    flex: 1;
    min-width: 0;
  }
</style>
