<script lang="ts">
  import { ask } from "@tauri-apps/plugin-dialog";
  import { api, type NetworkInfo } from "../engine/models";
  import { CORE_NETWORKS, networkColor, networkName } from "../engine/networks";
  import { t } from "../i18n";
  import { app } from "../state/app.svelte";
  import NetworkGlyph from "../ui/NetworkGlyph.svelte";
  import Switch from "../ui/Switch.svelte";
  import LoginFlow from "./LoginFlow.svelte";
  import PhoneLink from "./PhoneLink.svelte";
  import Plus from "phosphor-svelte/lib/Plus";
  import SignOut from "phosphor-svelte/lib/SignOut";
  import Star from "phosphor-svelte/lib/Star";
  import Flask from "phosphor-svelte/lib/Flask";
  import Lightbulb from "phosphor-svelte/lib/Lightbulb";
  import Modal from "../ui/Modal.svelte";
  import { toast } from "../state/toast.svelte";

  let login = $state<NetworkInfo | null>(null);

  // Networks less tested (LinkedIn…) only with Labs' switch on, or once an account is there.
  let shown = $derived(app.networks.filter((n) => CORE_NETWORKS.has(n.id) || n.logins.length > 0 || app.prefs.experimentalNetworks));

  async function makeDefault(network: string, loginId: string) {
    if (await app.setDefaultLogin(network, loginId)) toast(t("%1 is now the default account", app.accountName(network, loginId)));
  }

  // Suggesting a network Mosaik doesn't have yet.
  let suggesting = $state(false);
  let suggestName = $state("");
  let suggestNote = $state("");
  async function suggest() {
    const ok = await app.run(() => api.suggestNetwork(suggestName.trim(), suggestNote.trim()).then(() => true));
    if (ok) {
      toast(t("Thanks! Your idea was sent."));
      suggesting = false;
      suggestName = suggestNote = "";
    }
  }

  function stateLabel(s: string): { label: string; color: string } {
    const u = s.toUpperCase();
    if (u === "PHONE_OFFLINE") return { label: t("Phone offline"), color: "var(--text-3)" };
    if (u === "CONNECTED") return { label: t("Connected"), color: "var(--green)" };
    if (u.includes("CONNECTING") || u === "BACKFILLING") return { label: t("Connecting…"), color: "var(--orange)" };
    if (u.includes("LOGGED_OUT") || u.includes("BAD_CREDENTIALS")) return { label: t("Logged out"), color: "var(--red)" };
    return { label: t("Disconnected"), color: "var(--text-3)" };
  }

  // Snapchat on a paired computer: the phone's own login and key, never a second one.
  async function snapHere(loginId: string) {
    const ok = await app.run(() => api.linkSnapHere(loginId).then(() => true));
    if (ok) toast(t("Snapchat now works on this computer without the phone."));
    app.loadNetworks();
    app.loadRooms();
  }

  async function useHere(loginId: string) {
    await app.run(() => api.snapUseHere(loginId));
    app.loadNetworks();
  }

  async function logout(n: NetworkInfo, loginId: string) {
    if (!(await ask(`${t("Log out")} — ${networkName(n.id)} ?`, { kind: "warning" }))) return;
    await app.run(() => api.logout(n.id, loginId));
    app.loadNetworks();
    app.loadRooms();
  }
</script>

<div class="page">
  <div class="inner">
    <h1>{t("Accounts")}</h1>
    {#if app.connected.length === 0}
      <div class="welcome glass">
        <img src="/icon.png" alt="" width="64" height="64" />
        <div>
          <h2>{t("Welcome to Mosaik")}</h2>
          <p class="dim">{t("Mosaik puts all your chats in one inbox. Everything runs on this computer: no server in between.")}</p>
          <p class="dim">{t("Add your first account to see your chats here.")}</p>
        </div>
      </div>
    {/if}

    <PhoneLink />

    <div class="grid">
      {#each shown as n (n.id)}
        <div class="card" style="--net:{networkColor(n.id)}">
          <div class="card-head">
            <NetworkGlyph network={n.id} size={34} />
            <div class="grow">
              <div class="nname">{networkName(n.id)}{#if !CORE_NETWORKS.has(n.id)} <span class="beta">{t("Experimental")}</span>{/if}</div>
              {#if n.logins.length === 0}<div class="sub">{n.setup_error || n.note || t("Add an account")}</div>{/if}
            </div>
            {#if n.logins.length}
              <span class="pause" title={n.paused ? t("Resume") : t("Pause")}>
                <Switch checked={!n.paused} onchange={(v) => app.run(() => api.setNetworkPaused(n.id, !v)).then(() => app.loadNetworks())} />
              </span>
            {/if}
          </div>
          {#each n.logins as l (l.id)}
            {@const st = stateLabel(n.paused ? "PAUSED" : l.state)}
            <div class="login-row">
              <span class="dot" style="background:{n.paused ? 'var(--text-3)' : st.color}"></span>
              <button class="grow ellipsis who" title={t("Your profile")} onclick={() => (app.modal = { name: "profile", arg: { network: n.id, loginId: l.id } })}>{l.name || l.id}</button>
              <span class="sub" class:warn={!n.paused && l.warning === "open_elsewhere"} title={l.via_phone ? t("The phone runs this account for the computer: it has to stay on and online.") : l.warning === "open_elsewhere" ? t("Snapchat is open elsewhere (Snapchat Web or another device): new messages can't be read here.") : undefined}>{n.paused ? t("Paused") : l.via_phone ? `${st.label} · ${t("through the phone")}` : l.warning === "open_elsewhere" ? `${st.label} · ${t("open elsewhere, new messages can't be read here")}` : st.label}</span>
              {#if l.via_phone && n.id === "snapchat"}
                <button class="btn small here" title={t("Works without the phone: this computer uses the phone's Snapchat login.")} onclick={() => snapHere(l.id)}>{t("Log in here")}</button>
              {:else if l.via_phone && n.flows.length}
                <button class="btn small here" title={t("Works without the phone: this computer gets a login of its own.")} onclick={() => (login = n)}>{t("Log in here")}</button>
              {/if}
              {#if !n.paused && l.warning === "open_elsewhere"}
                <button class="btn small here" title={t("Snapchat is open elsewhere (Snapchat Web or another device): new messages can't be read here.")} onclick={() => useHere(l.id)}>{t("Use Snapchat here")}</button>
              {/if}
              {#if n.logins.length > 1}
                {@const isDefault = app.defaultLogin(n.id) === l.id}
                <button
                  class="icon-btn star"
                  class:on={isDefault}
                  title={isDefault ? t("Default account") : t("Make it the default account")}
                  aria-label={isDefault ? t("Default account") : t("Make it the default account")}
                  disabled={isDefault}
                  onclick={() => makeDefault(n.id, l.id)}><Star size={15} weight={isDefault ? "fill" : "regular"} /></button
                >
              {/if}
              {#if !l.via_phone}<button class="icon-btn" title={t("Log out")} aria-label={t("Log out")} onclick={() => logout(n, l.id)}><SignOut size={15} /></button>{/if}
            </div>
          {/each}
          {#if n.flows.length}
            <button class="add" onclick={() => (login = n)}><Plus size={14} /> {t("Add an account")}</button>
          {/if}
        </div>
      {/each}
    </div>

    <div class="more">
      {#if !app.prefs.experimentalNetworks}
        <button
          class="btn"
          onclick={() => {
            app.view = "settings";
            app.settingsSection = "labs";
          }}><Flask size={15} /> {t("More networks in Labs")}</button
        >
      {/if}
      <button class="btn" onclick={() => (suggesting = true)}><Lightbulb size={15} /> {t("Suggest a network")}</button>
    </div>
    {#if app.networks.some((n) => n.logins.length > 1)}
      <p class="hint dim">{t("With several accounts on a network, the star marks the one used when none is chosen: new chats, stories, notes, profiles.")}</p>
    {/if}
  </div>
</div>

{#if suggesting}
  <Modal onclose={() => (suggesting = false)} width={420} title={t("Suggest a network")}>
    <p class="dim">{t("Which network would you like to see in Mosaik?")}</p>
    <input class="field" placeholder={t("Which network?")} bind:value={suggestName} />
    <textarea class="field area" rows="3" placeholder={t("Anything to add (optional)")} bind:value={suggestNote}></textarea>
    <div class="actions">
      <button class="btn" onclick={() => (suggesting = false)}>{t("Cancel")}</button>
      <button class="btn primary" disabled={!suggestName.trim()} onclick={suggest}>{t("Send")}</button>
    </div>
  </Modal>
{/if}

{#if login}
  <LoginFlow network={login.id} flows={login.flows} onclose={() => (login = null)} />
{/if}

<style>
  .here {
    padding: 3px 10px;
    font-size: 12px;
    flex: none;
  }
  .beta {
    font-size: 10px;
    font-weight: 600;
    padding: 1px 6px;
    border-radius: 99px;
    background: color-mix(in srgb, var(--purple) 18%, transparent);
    color: var(--purple);
    vertical-align: 2px;
  }
  .star {
    color: var(--text-3);
  }
  .star.on {
    color: var(--orange);
    opacity: 1;
  }
  .more {
    display: flex;
    gap: 8px;
    margin-top: 16px;
  }
  .more .btn {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .hint {
    font-size: 12px;
    margin: 10px 2px 0;
  }
  .area {
    resize: none;
    font: inherit;
    margin-top: 8px;
    width: 100%;
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    margin-top: 12px;
  }
  .who {
    text-align: left;
    min-width: 0;
  }
  .who:hover {
    text-decoration: underline;
  }
  .page {
    flex: 1;
    overflow-y: auto;
    padding: 48px 28px 28px;
  }
  .inner {
    max-width: 860px;
    margin: 0 auto;
  }
  h1 {
    font-family: var(--font-display);
    font-size: 26px;
    margin: 0 0 18px;
  }
  .welcome {
    display: flex;
    gap: 18px;
    align-items: center;
    padding: 18px 20px;
    border-radius: 18px;
    background: var(--glass-strong);
    margin-bottom: 18px;
  }
  .welcome img {
    border-radius: 22%;
  }
  .welcome h2 {
    margin: 0 0 4px;
    font-size: 17px;
  }
  .welcome p {
    margin: 2px 0;
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(250px, 1fr));
    gap: 12px;
  }
  .card {
    background: var(--card);
    border-radius: 16px;
    padding: 14px;
    display: flex;
    flex-direction: column;
    gap: 8px;
    box-shadow: var(--shadow-soft);
  }
  .card-head {
    display: flex;
    align-items: center;
    gap: 10px;
  }
  .grow {
    flex: 1;
    min-width: 0;
  }
  .nname {
    font-weight: 600;
    font-size: 14px;
  }
  .sub {
    font-size: 11.5px;
    color: var(--text-2);
  }
  .sub.warn {
    color: var(--orange);
  }
  .login-row {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 6px 4px 6px 8px;
    border-radius: 10px;
    background: var(--fill);
  }
  .dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    flex: none;
  }
  .add {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 5px;
    padding: 7px;
    border-radius: 10px;
    color: var(--blue);
    font-weight: 500;
    font-size: 12.5px;
  }
  .add:hover {
    background: color-mix(in srgb, var(--blue) 10%, transparent);
  }
</style>
