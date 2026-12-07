<script lang="ts">
  // The dialogs added for parity with the phone: reminders, Discord's voice channels and
  // stickers, a location, a contact card, a Snap or a view-once photo to send, a Telegram topic,
  // a group's invite link.
  import { api } from "../engine/models";
  import { errText } from "../util/said";
  import { mediaSrc } from "../engine/networks";
  import { parse, pickFile } from "../engine/transport";
  import { fullDate, t } from "../i18n";
  import { app } from "../state/app.svelte";
  import { toast } from "../state/toast.svelte";
  import Avatar from "../ui/Avatar.svelte";
  import Modal from "../ui/Modal.svelte";
  import Segmented from "../ui/Segmented.svelte";
  import Spinner from "../ui/Spinner.svelte";
  import Microphone from "phosphor-svelte/lib/MicrophoneSlash";
  import SpeakerSlash from "phosphor-svelte/lib/SpeakerSlash";
  import Copy from "phosphor-svelte/lib/Copy";

  let m = $derived(app.modal);
  const close = () => (app.modal = null);

  /** A <input type="datetime-local"> value, `ms` from now. */
  function localInput(ms: number) {
    const d = new Date(Date.now() + ms);
    d.setSeconds(0, 0);
    return new Date(d.getTime() - d.getTimezoneOffset() * 60000).toISOString().slice(0, 16);
  }

  // ---- Add someone to a group (ContactPickerDialog on the phone) ----
  let amQuery = $state("");
  let amList = $state<any[]>([]);
  let amBusy = $state(false);
  $effect(() => {
    if (m?.name !== "add-member") return;
    const { network, login } = m.arg;
    const q = amQuery.trim();
    const timer = setTimeout(async () => {
      const raw = q.length >= 2 ? await api.searchUsersAs(network, login, q).catch(() => "[]") : await api.contactsAs(network, login).catch(() => "[]");
      let list = parse<any[]>(raw, []);
      if (q && q.length < 2) list = list.filter((c) => (c.name ?? "").toLowerCase().includes(q.toLowerCase()));
      amList = list.slice(0, 80);
    }, 250);
    return () => clearTimeout(timer);
  });
  async function addMember(c: any) {
    if (amBusy || m?.name !== "add-member") return;
    amBusy = true;
    const { roomId, done } = m.arg;
    const ok = await app.run(() => api.setMembership(roomId, c.mxid || c.id, "invite").then(() => true), t("%1 was added", c.name || c.id));
    amBusy = false;
    if (ok) {
      amQuery = "";
      close();
      done?.();
    }
  }

  // ---- Remind me ----
  let remAt = $state("");
  $effect(() => {
    if (m?.name === "remind") remAt = localInput(3600_000);
  });
  const PRESETS = [
    { label: "20 min", ms: 20 * 60_000 },
    { label: "1 h", ms: 3600_000 },
    { label: "3 h", ms: 3 * 3600_000 },
    { label: t("Tomorrow"), ms: 0 },
  ];
  function preset(ms: number) {
    if (ms) remAt = localInput(ms);
    else {
      const d = new Date();
      d.setDate(d.getDate() + 1);
      d.setHours(9, 0, 0, 0);
      remAt = localInput(d.getTime() - Date.now());
    }
  }
  async function remind() {
    const at = new Date(remAt).getTime();
    if (!at || at < Date.now()) return;
    const a = m!.arg;
    const text = a.msg.content?.body || a.msg.sender_name || "";
    const ok = await app.run(() => api.reminderAdd(a.roomId, a.roomName, text, at));
    if (ok !== undefined) {
      toast(t("Reminder set: ") + fullDate(at));
      app.loadReminders();
      close();
    }
  }

  // ---- Discord voice channels ----
  let dcChannels = $state<any[] | null>(null);
  let dcError = $state("");
  $effect(() => {
    if (m?.name !== "dc-voice") return;
    const roomId = m.arg.roomId;
    dcChannels = null;
    dcError = "";
    // Kept fresh while open: people come and go.
    const load = () =>
      api
        .discordVoiceChannels(roomId)
        .then((s) => {
          dcChannels = parse<any>(s, {}).channels ?? [];
          dcError = "";
        })
        .catch((e) => (dcError = errText(e)));
    load();
    const timer = setInterval(load, 4000);
    return () => clearInterval(timer);
  });
  async function joinVoice(c: any) {
    const roomId = m!.arg.roomId;
    const id = await app.run(() => api.discordJoinVoice(roomId, c.id));
    if (id) {
      app.call = { id, network: "discord", state: "connecting", name: c.name, video: false, outgoing: true, reason: "", emojis: "", audio: true };
      close();
    }
  }

  // ---- Discord stickers ----
  let dcStickers = $state<any[] | null>(null);
  $effect(() => {
    if (m?.name !== "dc-stickers") return;
    dcStickers = null;
    api
      .discordStickers(m.arg.roomId)
      .then((s) => (dcStickers = parse<any[]>(s, [])))
      .catch((e) => {
        dcStickers = [];
        app.run(() => Promise.reject(e));
      });
  });
  async function sendDcSticker(s: any) {
    const roomId = m!.arg.roomId;
    close();
    await app.run(() => api.discordSendSticker(roomId, s.id));
  }

  // ---- Location ----
  let locQuery = $state("");
  let locLat = $state("");
  let locLon = $state("");
  let locName = $state("");
  /** "46.52, 6.63" or a geo:/maps link pasted: read into the fields. */
  $effect(() => {
    const q = locQuery.trim();
    const mm = /(-?\d{1,2}\.\d+)\s*[,; ]\s*(-?\d{1,3}\.\d+)/.exec(q) ?? /[@=](-?\d{1,2}\.\d+),(-?\d{1,3}\.\d+)/.exec(q);
    if (mm) {
      locLat = mm[1];
      locLon = mm[2];
    }
  });
  async function sendLocation() {
    const lat = Number(locLat);
    const lon = Number(locLon);
    if (!isFinite(lat) || !isFinite(lon) || Math.abs(lat) > 90 || Math.abs(lon) > 180) return;
    const ok = await app.run(() => api.sendLocation(m!.arg.roomId, lat, lon, locName.trim()));
    if (ok !== undefined) {
      locQuery = locLat = locLon = locName = "";
      close();
    }
  }

  // ---- Contact card ----
  let ctName = $state("");
  let ctPhones = $state("");
  async function sendContact() {
    const phones = ctPhones
      .split(/[\n,;]+/)
      .map((p) => p.trim())
      .filter(Boolean);
    if (!ctName.trim() || !phones.length) return;
    const ok = await app.run(() => api.sendContact(m!.arg.roomId, ctName.trim(), JSON.stringify(phones)));
    if (ok !== undefined) {
      ctName = ctPhones = "";
      close();
    }
  }

  // ---- A Snap (timer) or a view-once photo ----
  let snapPath = $state("");
  let snapTimer = $state("0");
  $effect(() => {
    if (m?.name === "send-snap" || m?.name === "send-view-once") snapPath = m.arg.path ?? "";
  });
  async function pickMedia() {
    const f = await pickFile({ name: "Media", extensions: ["jpg", "jpeg", "png", "webp", "heic", "mp4", "mov", "webm"] });
    if (f) snapPath = String(f);
  }
  async function sendSnap() {
    if (!snapPath) return;
    const roomId = m!.arg.roomId;
    const path = snapPath;
    const kind = m!.name;
    close();
    if (kind === "send-snap") await app.run(() => api.sendSnap(roomId, path, Number(snapTimer)));
    else await app.run(() => api.sendViewOnce(roomId, path));
    snapPath = "";
  }

  // ---- Telegram topic ----
  let topicTitle = $state("");
  async function createTopic() {
    if (!topicTitle.trim()) return;
    const room = await app.run(() => api.createTopic(m!.arg.roomId, topicTitle.trim()));
    if (room) {
      topicTitle = "";
      close();
      app.open(room);
    }
  }

  // ---- Your profile on a network ----
  let prof = $state<any>(null);
  let profName = $state("");
  let profAbout = $state("");
  $effect(() => {
    if (m?.name !== "profile") return;
    const { network, loginId } = m.arg;
    prof = null;
    api
      .myProfile(network, loginId)
      .then((x) => {
        prof = parse<any>(x, {});
        profName = prof.name ?? "";
        profAbout = prof.about ?? "";
      })
      .catch((e) => {
        close();
        app.run(() => Promise.reject(e));
      });
  });
  async function saveProfile() {
    const { network, loginId } = m!.arg;
    if (profName.trim() && profName !== (prof.name ?? "")) await app.run(() => api.setMyName(network, loginId, profName.trim()));
    if (profAbout !== (prof.about ?? "")) await app.run(() => api.setMyAbout(network, loginId, profAbout));
    app.loadNetworks();
    close();
  }
  async function profilePhoto() {
    const f = await pickFile({ name: "Image", extensions: ["jpg", "jpeg", "png", "webp"] });
    if (!f) return;
    const { network, loginId } = m!.arg;
    await app.run(() => api.setMyAvatar(network, loginId, String(f)), "✓");
    prof = parse<any>(await api.myProfile(network, loginId).catch(() => "{}"), prof);
  }

  // ---- Invite link ----
  let invite = $state("");
  $effect(() => {
    if (m?.name !== "invite") return;
    invite = "";
    api
      .inviteLink(m.arg.roomId)
      .then((l) => (invite = l))
      .catch((e) => {
        close();
        app.run(() => Promise.reject(e));
      });
  });
</script>

{#if m?.name === "remind"}
  <Modal onclose={close} title={t("Remind me")} width={380}>
    <div class="form">
      <p class="dim quote ellipsis">{m.arg.msg.content?.body || m.arg.roomName}</p>
      <div class="presets">
        {#each PRESETS as p}<button class="chip" onclick={() => preset(p.ms)}>{p.label}</button>{/each}
      </div>
      <input class="field" type="datetime-local" bind:value={remAt} />
    </div>
    {#snippet footer()}
      <button class="btn" onclick={close}>{t("Cancel")}</button>
      <button class="btn primary" onclick={remind}>{t("Remind me")}</button>
    {/snippet}
  </Modal>
{:else if m?.name === "dc-voice"}
  <Modal onclose={close} title={t("Voice channels")} width={420}>
    <div class="voice">
      {#if dcChannels === null && !dcError}
        <div class="center"><Spinner /></div>
      {:else if dcError && !dcChannels}
        <p class="dim">{dcError}</p>
      {:else if !dcChannels?.length}
        <p class="dim">{t("No voice channels here")}</p>
      {:else}
        {#each dcChannels as c, i (c.id)}
          {#if c.category && c.category !== dcChannels[i - 1]?.category}<div class="section-title">{c.category}</div>{/if}
          <div class="vc">
            <span class="grow">{c.kind === 13 ? "🎙" : "🔊"} {c.name}</span>
            <button class="btn sm" onclick={() => joinVoice(c)}>{t("Join")}</button>
          </div>
          {#each c.members ?? [] as p (p.id)}
            <div class="vm">
              <Avatar name={p.name} src={p.avatar} size={22} />
              <span class="grow ellipsis">{p.name || t("Someone")}</span>
              {#if p.stream}<span class="live">{t("LIVE")}</span>{/if}
              {#if p.video}<span>📹</span>{/if}
              {#if p.deaf}<SpeakerSlash size={14} />{:else if p.mute}<Microphone size={14} />{/if}
            </div>
          {/each}
        {/each}
      {/if}
    </div>
  </Modal>
{:else if m?.name === "dc-stickers"}
  <Modal onclose={close} title={t("Discord stickers")} width={460}>
    {#if dcStickers === null}
      <div class="center"><Spinner /></div>
    {:else if !dcStickers.length}
      <p class="dim">{t("No stickers here")}</p>
    {:else}
      <div class="stickers">
        {#each dcStickers as s (s.id)}
          <button class="st" title={s.name} onclick={() => sendDcSticker(s)}>
            <!-- Lottie stickers aren't drawn here: their name instead. -->
            {#if s.format !== 3}<img src={mediaSrc(s.url)} alt={s.name} loading="lazy" />{:else}<span>{s.name}</span>{/if}
          </button>
        {/each}
      </div>
    {/if}
  </Modal>
{:else if m?.name === "location"}
  <Modal onclose={close} title={t("Location")} width={400}>
    <div class="form">
      <input class="field" placeholder={t("Coordinates or a map link")} bind:value={locQuery} />
      <div class="two">
        <input class="field" placeholder={t("Latitude")} bind:value={locLat} />
        <input class="field" placeholder={t("Longitude")} bind:value={locLon} />
      </div>
      <input class="field" placeholder={t("Place name (optional)")} bind:value={locName} />
      {#if locLat && locLon}
        <a class="dim small" href="https://www.openstreetmap.org/?mlat={locLat}&mlon={locLon}#map=16/{locLat}/{locLon}" target="_blank" rel="noreferrer">{t("Check on the map")} ↗</a>
      {/if}
    </div>
    {#snippet footer()}
      <button class="btn" onclick={close}>{t("Cancel")}</button>
      <button class="btn primary" disabled={!locLat || !locLon} onclick={sendLocation}>{t("Send")}</button>
    {/snippet}
  </Modal>
{:else if m?.name === "contact"}
  <Modal onclose={close} title={t("Contact")} width={380}>
    <div class="form">
      <input class="field" placeholder={t("Name")} bind:value={ctName} />
      <textarea class="field" rows="3" placeholder={t("Phone numbers, one per line")} bind:value={ctPhones}></textarea>
    </div>
    {#snippet footer()}
      <button class="btn" onclick={close}>{t("Cancel")}</button>
      <button class="btn primary" onclick={sendContact}>{t("Send")}</button>
    {/snippet}
  </Modal>
{:else if m?.name === "send-snap" || m?.name === "send-view-once"}
  <Modal onclose={close} title={m.name === "send-snap" ? t("Send a Snap") : t("View once photo or video")} width={400}>
    <div class="form">
      <button class="btn" onclick={pickMedia}>{snapPath ? snapPath.split(/[\\/]/).pop() : t("Choose a photo or video")}</button>
      {#if m.name === "send-snap"}
        <span class="dim small">{t("How long it shows")}</span>
        <Segmented
          bind:value={snapTimer}
          options={[
            { id: "0", label: "∞" },
            { id: "3", label: "3 s" },
            { id: "5", label: "5 s" },
            { id: "10", label: "10 s" },
          ]}
        />
      {:else}
        <span class="dim small">{t("It can be opened once, then it disappears.")}</span>
      {/if}
    </div>
    {#snippet footer()}
      <button class="btn" onclick={close}>{t("Cancel")}</button>
      <button class="btn primary" disabled={!snapPath} onclick={sendSnap}>{t("Send")}</button>
    {/snippet}
  </Modal>
{:else if m?.name === "topic"}
  <Modal onclose={close} title={t("New topic")} width={380}>
    <input class="field" placeholder={t("Title")} bind:value={topicTitle} onkeydown={(e) => e.key === "Enter" && createTopic()} />
    {#snippet footer()}
      <button class="btn" onclick={close}>{t("Cancel")}</button>
      <button class="btn primary" onclick={createTopic}>{t("Create")}</button>
    {/snippet}
  </Modal>
{:else if m?.name === "profile"}
  <Modal onclose={close} title={t("Your profile")} width={380}>
    {#if !prof}
      <div class="center"><Spinner /></div>
    {:else}
      <div class="form prof">
        <button class="pphoto" disabled={!prof.can_edit} title={prof.can_edit ? t("Change photo") : ""} onclick={profilePhoto}>
          <Avatar name={prof.name || prof.username || ""} src={prof.avatar_file ? "file:" + prof.avatar_file : prof.avatar} size={84} />
        </button>
        {#if prof.username}<span class="dim">@{prof.username}</span>{/if}
        {#if prof.phone}<span class="dim">{prof.phone}</span>{/if}
        {#if prof.can_edit}
          <input class="field" placeholder={t("Name")} bind:value={profName} />
          <textarea class="field" rows="2" placeholder={t("About")} bind:value={profAbout}></textarea>
        {:else}
          <b>{prof.name}</b>
          <p class="dim small">{t("This network doesn't let its profile be changed from here.")}</p>
        {/if}
      </div>
    {/if}
    {#snippet footer()}
      <button class="btn" onclick={close}>{prof?.can_edit ? t("Cancel") : t("Close")}</button>
      {#if prof?.can_edit}<button class="btn primary" onclick={saveProfile}>{t("Save")}</button>{/if}
    {/snippet}
  </Modal>
{:else if m?.name === "add-member"}
  <Modal onclose={close} title={t("Add to %1", m.arg.name || t("the group"))} width={420}>
    <div class="form">
      <!-- svelte-ignore a11y_autofocus -->
      <input class="field" placeholder={t("Name or phone number")} bind:value={amQuery} autofocus />
      <div class="people">
        {#each amList as c (c.mxid || c.id)}
          <button class="person" disabled={amBusy} onclick={() => addMember(c)}>
            <Avatar name={c.name || c.id} src={c.avatar_url ?? c.avatar ?? ""} size={34} />
            <span class="pcol">
              <b class="ellipsis">{c.name || c.id}</b>
              {#if c.identifiers?.[0]}<span class="small dim ellipsis">{String(c.identifiers[0]).replace(/^tel:/, "")}</span>{/if}
            </span>
          </button>
        {:else}
          <p class="small dim">{amQuery.trim() ? t("No results") : t("No contacts yet")}</p>
        {/each}
      </div>
    </div>
  </Modal>
{:else if m?.name === "invite"}
  <Modal onclose={close} title={t("Invite link")} width={420}>
    {#if !invite}
      <div class="center"><Spinner /></div>
    {:else}
      <div class="invite">
        <input class="field" readonly value={invite} />
        <button class="icon-btn" aria-label={t("Copy")} onclick={() => navigator.clipboard.writeText(invite).then(() => toast(t("Copied")))}><Copy size={17} /></button>
      </div>
    {/if}
  </Modal>
{/if}

<style>
  .form {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .quote {
    margin: 0;
    font-style: italic;
  }
  .presets {
    display: flex;
    gap: 6px;
    flex-wrap: wrap;
  }
  .two {
    display: flex;
    gap: 8px;
  }
  .small {
    font-size: 12px;
  }
  .people {
    display: flex;
    flex-direction: column;
    max-height: 360px;
    overflow-y: auto;
  }
  .person {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 7px 8px;
    border-radius: 10px;
    text-align: left;
  }
  .person:hover:not(:disabled) {
    background: var(--hover);
  }
  .pcol {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  .center {
    display: flex;
    justify-content: center;
    padding: 24px;
  }
  .voice {
    display: flex;
    flex-direction: column;
    gap: 4px;
    max-height: 60vh;
    overflow-y: auto;
  }
  .vc {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 4px 0;
    font-weight: 500;
  }
  .vm {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 2px 0 2px 22px;
    font-size: 13px;
    color: var(--text-2);
  }
  .live {
    color: #da373c;
    font-size: 10.5px;
    font-weight: 700;
  }
  .btn.sm {
    padding: 4px 12px;
    font-size: 12px;
  }
  .stickers {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(84px, 1fr));
    gap: 6px;
    max-height: 60vh;
    overflow-y: auto;
  }
  .st {
    aspect-ratio: 1;
    border-radius: 10px;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 6px;
    font-size: 11px;
  }
  .st:hover {
    background: var(--hover);
  }
  .st img {
    max-width: 100%;
    max-height: 100%;
    object-fit: contain;
  }
  .prof {
    align-items: center;
    text-align: center;
  }
  .prof .field {
    width: 100%;
  }
  .pphoto {
    border-radius: 50%;
  }
  .invite {
    display: flex;
    gap: 8px;
    align-items: center;
  }
</style>
