<script lang="ts">
  // The phone this computer gets its accounts from (engine link/): pairing by QR code, the
  // 6-digit check (confirmed on the phone; "This isn't my phone" ends it on both), the accounts
  // coming over, then the phone's state and a way to remove it.
  import { ask } from "@tauri-apps/plugin-dialog";
  import { errText } from "../util/said";
  import { onDestroy } from "svelte";
  import { api } from "../engine/models";
  import { networkName } from "../engine/networks";
  import { onChange, parse } from "../engine/transport";
  import { t } from "../i18n";
  import { app } from "../state/app.svelte";
  import { takePhoneSettings } from "../state/phoneSettings";
  import Modal from "../ui/Modal.svelte";
  import LoginFlow from "./LoginFlow.svelte";
  import QrCode from "../ui/QrCode.svelte";
  import DeviceMobile from "phosphor-svelte/lib/DeviceMobile";

  interface Device { id: string; name: string; platform: string; online: boolean; via: string; last_ms: number }
  interface Step { network: string; login_id: string; status: string; detail: string }

  let devices = $state<Device[]>([]);
  let open = $state(false);
  let qr = $state("");
  let code = $state("");
  /** The device asking to pair (its own name for itself), and whether the user said it isn't
   *  theirs: the engine ends that pairing on both devices, and one confirmed on that device in
   *  the meantime is undone at once. */
  let asking = $state("");
  let refused = false;
  let phase = $state<"qr" | "confirm" | "transfer" | "done">("qr");
  let steps = $state<Step[]>([]);
  let tgPassword = $state<{ slot: number; hint: string } | null>(null);
  let password = $state("");
  let error = $state("");
  let timer: ReturnType<typeof setInterval> | undefined;

  const phone = $derived(devices[0]);
  /** A network the phone would run for the computer, logged in here instead. */
  let loginHere = $state<string | null>(null);
  /** The phone's settings: offered once its accounts are here, then taken. */
  let settings = $state<"offer" | "taking" | "taken">("offer");
  async function takeSettings() {
    settings = "taking";
    const ok = await app.run(() => takePhoneSettings().then(() => true));
    settings = ok ? "taken" : "offer";
  }
  const flowsOf = (network: string) => app.networks.find((n) => n.id === network)?.flows ?? [];

  /** Snapchat without the phone: its own login and key copied, never a second login (two
   *  would take the chats' key from each other). */
  async function snapHere(loginId: string) {
    const ok = await app.run(() => api.linkSnapHere(loginId).then(() => true));
    if (ok) {
      steps = steps.map((s) => (s.network === "snapchat" && s.detail === "hosted" ? { ...s, detail: "clone" } : s));
      app.loadNetworks();
      app.loadRooms();
    }
  }

  async function load() {
    devices = parse<Device[]>(await api.linkDevices(), []);
  }
  load();

  /** A new QR code, with why the last one ended (`msg`), if it did. */
  async function newQr(msg = "") {
    error = msg;
    try {
      qr = await api.linkPairOffer();
    } catch (e) {
      error = errText(e);
    }
  }

  function start() {
    open = true;
    phase = "qr";
    steps = [];
    code = "";
    asking = "";
    refused = false;
    newQr();
    // The code is valid 60 s: a fresh one before that, while it is on screen.
    timer = setInterval(() => phase === "qr" && newQr(), 55_000);
  }

  /** "This isn't my phone": the pairing ends on both devices. */
  function notMine() {
    refused = true;
    api.linkPairConfirm(false).catch(() => {});
  }

  /** Why a pairing ended before the phone's yes (the engine's `rejected` reasons). */
  function endedText(why: string): string {
    if (why === "refused") return t("Cancelled on the phone.");
    if (why === "expired") return t("Too late: scan the new code.");
    if (why === "code") return t("The codes don't match: scan the new code.");
    return t("The connection was lost: scan the new code.");
  }

  function close() {
    // Closed while a device waits for its confirmation: not this computer's phone.
    if (phase === "confirm") notMine();
    open = false;
    clearInterval(timer);
    load();
  }

  const off = onChange((c) => {
    if (c.kind !== "link" || !c.data) return;
    const d = c.data;
    switch (d.state) {
      case "confirm":
        // A new device asking replaces the one refused before (one pairing waits at a time).
        refused = false;
        error = "";
        code = d.code;
        asking = d.name ?? "";
        phase = "confirm";
        break;
      case "paired":
        if (refused) {
          // Someone else's device (the code was seen on this screen): removed at once.
          refused = false;
          if (d.device) app.run(() => api.linkUnpair(d.device)).then(() => (load(), app.loadNetworks(), app.loadRooms()));
          break;
        }
        phase = "transfer";
        load();
        break;
      case "rejected":
        if (phase !== "confirm") break;
        phase = "qr";
        newQr(endedText(d.why ?? ""));
        break;
      case "outdated":
        // The phone's Mosaik has no check code: it must be updated first.
        if (!open) break;
        phase = "qr";
        newQr(t("Mosaik on your phone is too old: update it, then scan the new code."));
        break;
      case "leaked":
        // A second device used the code (someone saw this screen): nothing is kept.
        if (!open) break;
        phase = "qr";
        steps = [];
        newQr(t("Another device also used this code, so the connection was cancelled. Scan the new code with your phone."));
        load();
        break;
      case "transfer": {
        if (!d.network) {
          if (d.status === "error") error = d.detail;
          break;
        }
        const i = steps.findIndex((s) => s.network === d.network && s.login_id === d.login_id);
        const s = { network: d.network, login_id: d.login_id, status: d.status, detail: d.detail };
        if (i >= 0) steps[i] = s;
        else steps.push(s);
        break;
      }
      case "telegram_password":
        tgPassword = { slot: d.slot, hint: d.hint || "" };
        break;
      case "transfer_done":
        phase = "done";
        app.loadNetworks();
        app.loadRooms();
        break;
      case "online":
      case "offline":
      case "unpaired":
        load();
        if (d.state === "unpaired") {
          app.loadNetworks();
          app.loadRooms();
        }
        break;
    }
  });
  onDestroy(() => {
    off();
    clearInterval(timer);
  });

  async function sendPassword() {
    if (!tgPassword) return;
    try {
      await api.linkTelegramPassword(tgPassword.slot, password);
      steps = steps.map((s) => (s.network === "telegram" ? { ...s, status: "done", detail: "new" } : s));
      tgPassword = null;
      password = "";
      app.loadNetworks();
    } catch (e) {
      error = errText(e);
    }
  }

  async function unpair() {
    if (!phone) return;
    if (!(await ask(t("Disconnect %1? The accounts that came from it leave this computer.").replace("%1", phone.name), { kind: "warning" }))) return;
    await app.run(() => api.linkUnpair(phone.id));
    await load();
    app.loadNetworks();
    app.loadRooms();
  }

  function how(mode: string): string {
    if (mode === "clone") return t("same login as the phone");
    if (mode === "new") return t("login of its own");
    if (mode === "hosted") return t("through the phone");
    if (mode === "already") return t("already here");
    return mode;
  }
</script>

<div class="card phone glass">
  <div class="head">
    <DeviceMobile size={30} />
    <div class="grow">
      {#if phone}
        <div class="name">{phone.name}</div>
        <div class="sub">
          <span class="dot" style="background:{phone.online ? 'var(--green)' : 'var(--text-3)'}"></span>
          {phone.online ? (phone.via === "lan" ? t("Connected on this network") : t("Connected through the relay")) : t("Phone offline")}
        </div>
      {:else}
        <div class="name">{t("Your phone's accounts")}</div>
        <div class="sub">{t("Scan one code with Mosaik on your phone: all its accounts come here, and both keep working.")}</div>
      {/if}
    </div>
    {#if phone}
      <button class="btn" onclick={() => app.run(() => api.linkTransfer()).then(() => app.loadNetworks())}>{t("Get the accounts again")}</button>
      <button class="btn" title={t("Theme, Snaps in “All”, ghost mode, Snapchat's automatic saving, Labs.")} onclick={() => app.run(() => takePhoneSettings(), t("Settings taken from the phone"))}>{t("Take the phone's settings")}</button>
      <button class="btn" onclick={unpair}>{t("Disconnect")}</button>
    {:else}
      <button class="btn primary" onclick={start}>{t("Connect the phone")}</button>
    {/if}
  </div>
</div>

{#if open}
  <Modal onclose={close} width={440} title={t("Connect the phone")}>
    {#if phase === "qr"}
      <p class="dim">{t("On your phone, open Mosaik → Settings → Connected devices → Scan, and point it at this code.")}</p>
      <div class="center">{#if qr}<QrCode data={qr} size={240} />{/if}</div>
    {:else if phase === "confirm"}
      <p class="dim">{t("Check that your phone shows the same code, then confirm on the phone.")}</p>
      <div class="code">{code}</div>
      {#if asking}<p class="center"><b>{asking}</b></p>{/if}
      <div class="center"><button class="btn" onclick={() => (notMine(), (phase = "qr"), newQr())}>{t("This isn't my phone")}</button></div>
    {:else}
      <p class="dim">{phase === "done" ? t("Done: your phone's accounts are here.") : t("Your phone's accounts are coming over…")}</p>
      <ul class="steps">
        {#each steps as s (s.network + s.login_id)}
          <li>
            <span class="dot" style="background:{s.status === 'done' ? 'var(--green)' : s.status === 'error' ? 'var(--red)' : 'var(--orange)'}"></span>
            <b>{networkName(s.network)}</b>
            <span class="dim">{s.status === "error" ? s.detail : how(s.detail)}</span>
            {#if s.detail === "hosted" && s.status === "done" && s.network === "snapchat"}
              <button class="btn small here" title={t("Works without the phone: this computer uses the phone's Snapchat login.")} onclick={() => snapHere(s.login_id)}>{t("Log in here")}</button>
            {:else if s.detail === "hosted" && s.status === "done" && flowsOf(s.network).length}
              <button class="btn small here" title={t("Works without the phone: this computer gets a login of its own.")} onclick={() => (loginHere = s.network)}>{t("Log in here")}</button>
            {/if}
          </li>
        {/each}
      </ul>
      {#if tgPassword}
        <form class="pw" onsubmit={(e) => { e.preventDefault(); sendPassword(); }}>
          <label for="tgpw">{t("Telegram asks for your password on this computer")}{tgPassword.hint ? ` (${tgPassword.hint})` : ""}</label>
          <input id="tgpw" type="password" bind:value={password} autocomplete="off" />
          <button class="btn primary" type="submit">{t("Continue")}</button>
        </form>
      {/if}
      {#if phase === "done"}
        <!-- The phone's settings too, if wanted (not without asking: this computer may have its own). -->
        <div class="take group">
          {#if settings === "taken"}
            <span class="grow">✓ {t("Settings taken from the phone")}</span>
          {:else}
            <span class="grow">
              <b>{t("Take your phone's settings too?")}</b><br />
              <span class="dim small">{t("Theme, Snaps in “All”, ghost mode, Snapchat's automatic saving, Labs.")}</span>
            </span>
            <button class="btn" disabled={settings === "taking"} onclick={takeSettings}>{t("Take them")}</button>
          {/if}
        </div>
        <div class="center"><button class="btn primary big" onclick={close}>{t("Done")}</button></div>
      {/if}
    {/if}
    {#if error}<p class="err">{error}</p>{/if}
  </Modal>
{/if}

{#if loginHere}
  <LoginFlow
    network={loginHere}
    flows={flowsOf(loginHere)}
    onclose={() => {
      // Logged in here: the engine stops going through the phone for it.
      steps = steps.map((s) => (s.network === loginHere && s.detail === "hosted" && app.networks.find((n) => n.id === loginHere)?.logins.some((l) => !l.via_phone) ? { ...s, detail: "new" } : s));
      loginHere = null;
      app.loadNetworks();
      app.loadRooms();
    }}
  />
{/if}

<style>
  .here {
    margin-left: auto;
    padding: 3px 10px;
    font-size: 12px;
  }
  .phone { padding: 14px 16px; border-radius: 16px; margin-bottom: 18px; }
  .head { display: flex; align-items: center; gap: 12px; }
  .grow { flex: 1; min-width: 0; }
  .name { font-weight: 600; }
  .sub { font-size: 12.5px; color: var(--text-2); display: flex; align-items: center; gap: 6px; }
  .dot { width: 8px; height: 8px; border-radius: 50%; display: inline-block; flex: none; }
  .center { display: flex; justify-content: center; margin: 14px 0; }
  .code { font-size: 44px; font-weight: 700; letter-spacing: 0.15em; white-space: nowrap; text-align: center; margin: 18px 0; font-variant-numeric: tabular-nums; }
  .take { display: flex; align-items: center; gap: 12px; padding: 12px 14px; border-radius: 14px; margin: 6px 0 12px; }
  .take .small { font-size: 12px; }
  .steps { list-style: none; padding: 0; margin: 8px 0; display: flex; flex-direction: column; gap: 8px; }
  .steps li { display: flex; align-items: center; gap: 8px; }
  .dim { color: var(--text-2); }
  .pw { display: flex; flex-direction: column; gap: 8px; margin-top: 12px; }
  .pw input { padding: 8px 10px; border-radius: 10px; border: 1px solid var(--separator); background: var(--bg-2); color: var(--text); }
  .err { color: var(--red); font-size: 13px; }
</style>
