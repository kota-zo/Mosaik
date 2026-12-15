<script lang="ts" module>
  // Sheets shown over the app once in a while (Android's WhatsNew.kt and ServerPopups.kt):
  // "What's new" once after an update (not after a new install, and from About), and the
  // licence server's popups (a message, sharing, a link, the plans, the invitation screen or a
  // free Premium trial in one tap), each once (or again after its repeat_days), at most one per
  // opening of the app and never on top of the other.

  /** One line of what changed. */
  export interface NewItem {
    icon: string;
    color: string;
    text: string;
  }
  /** Newest first. Texts are the English originals, translated when shown. */
  export const RELEASES: { version: string; name: string; items: NewItem[] }[] = [
    {
      version: "0.2.1",
      name: "Mosaik 0.2.1",
      items: [
        { icon: "🔙", color: "#3A7BFF", text: tk("Go back with the mouse's back button, Alt+Left or Escape.") },
        { icon: "📞", color: "#34C759", text: tk("Incoming calls ring, with a notification.") },
        { icon: "📸", color: "#E1306C", text: tk("Instagram stays connected after you close the app.") },
        { icon: "💬", color: "#0084FF", text: tk("Messenger: older messages and group history load as you scroll up.") },
        { icon: "🎮", color: "#5865F2", text: tk("Discord: your servers in your own order, as in Discord.") },
      ],
    },
    {
      version: "0.2.0",
      name: "Mosaik 0.2",
      items: [
        { icon: "📸", color: "#E1306C", text: tk("Post one story to several accounts at once, with Instagram music, mentions and close friends.") },
        { icon: "🗳️", color: "#962FBF", text: tk("Instagram stories: vote on polls, open links and mentions, see the song.") },
        { icon: "🎁", color: "#FF9500", text: tk("Invite friends and get Premium for free.") },
        { icon: "🌙", color: "#5856D6", text: tk("Focus modes: quiet notifications, except from the chats you choose.") },
        { icon: "👥", color: "#3A7BFF", text: tk("Several accounts on every network, and a default account for each.") },
        { icon: "💼", color: "#0A66C2", text: tk("LinkedIn messages (experimental, in Labs).") },
        { icon: "📈", color: "#E1306C", text: tk("Instagram audience: who followed, who left, who doesn't follow back.") },
        { icon: "🌍", color: "#34C759", text: tk("Mosaik in German, Spanish, Italian and Portuguese.") },
      ],
    },
  ];

  import { tk } from "../i18n";
  import { errText } from "../util/said";

  export const sheets = $state<{ whatsNew: boolean; all: boolean }>({ whatsNew: false, all: false });

  /** "What's new" from About: every release. */
  export function showWhatsNew() {
    sheets.all = true;
    sheets.whatsNew = true;
  }
</script>

<script lang="ts">
  import { onMount } from "svelte";
  import { getVersion } from "@tauri-apps/api/app";
  import { version as bundledVersion } from "../../../package.json";
  import { openUrl } from "@tauri-apps/plugin-opener";
  import { api } from "../engine/models";
  import { mediaSrc } from "../engine/networks";
  import { inTauri, parse, shell } from "../engine/transport";
  import { lang, t } from "../i18n";
  import { app } from "../state/app.svelte";
  import { referral } from "../state/referral.svelte";
  import Spinner from "../ui/Spinner.svelte";

  interface Popup {
    id: string;
    emoji: string;
    image: string;
    title: string;
    text: string;
    button: string;
    later: string;
    action: string;
    url: string;
    share_text: string;
    days: number;
    repeat_days: number;
  }

  /** The Android versionCode whose popups this app can show (every action, the invitation screen). */
  const POPUP_VERSION = 18;
  const CHECK_EVERY_MS = 6 * 3600_000;

  let popup = $state<Popup | null>(null);
  let busy = $state(false);
  let error = $state("");
  let done = $state(false);
  let version = $state("");

  const store = {
    get: (k: string) => localStorage.getItem("mosaik." + k),
    set: (k: string, v: string) => localStorage.setItem("mosaik." + k, v),
  };

  function isHttps(url: string): boolean {
    try {
      const u = new URL(url);
      return u.protocol === "https:" && !!u.hostname && !u.username && !u.password;
    } catch {
      return false;
    }
  }

  /** Releases newer than the last version seen, up to this one. */
  function cmp(a: string, b: string): number {
    const pa = a.split(".").map(Number);
    const pb = b.split(".").map(Number);
    for (let i = 0; i < 3; i++) if ((pa[i] ?? 0) !== (pb[i] ?? 0)) return (pa[i] ?? 0) - (pb[i] ?? 0);
    return 0;
  }
  let shownReleases = $derived(
    sheets.all ? RELEASES : RELEASES.filter((r) => cmp(r.version, store.get("seenVersion") ?? "0.0.0") > 0 && cmp(r.version, version || "99.0.0") <= 0),
  );

  onMount(async () => {
    version = inTauri ? await getVersion().catch(() => bundledVersion) : bundledVersion;
    const seen = store.get("seenVersion");
    if (seen == null) {
      // A new install: nothing new to tell.
      store.set("seenVersion", version);
    } else if (cmp(version, seen) > 0 && RELEASES.some((r) => cmp(r.version, seen) > 0)) {
      setTimeout(() => {
        sheets.all = false;
        sheets.whatsNew = true;
      }, 1500);
      return; // one sheet per launch: the server's popup waits for the next one
    } else store.set("seenVersion", version);
    setTimeout(checkPopups, 5000);
  });

  async function checkPopups() {
    if (app.status !== "ready" || app.modal || sheets.whatsNew) return;
    const now = Date.now();
    if (now - Number(store.get("popups.checked") ?? 0) < CHECK_EVERY_MS) return;
    const first = Number(store.get("firstSeen") ?? 0) || (store.set("firstSeen", String(now)), now);
    const p = app.premium as any;
    const tier = !p.premium ? "free" : p.tier || "premium";
    const request = {
      lang,
      version: POPUP_VERSION,
      tier,
      days: Math.floor((now - first) / 86_400_000),
      device: await shell<string>("trial_device").catch(() => ""),
    };
    const list = parse<any>(await api.serverPopups(JSON.stringify(request)).catch(() => ""), null)?.popups;
    if (!Array.isArray(list)) return;
    // Counted as asked only once the server has answered (offline, it's asked again next time).
    store.set("popups.checked", String(now));
    for (const o of list) {
      const pp: Popup = {
        id: o.id ?? "",
        emoji: o.emoji ?? "",
        image: isHttps(o.image ?? "") ? o.image : "",
        title: o.title ?? "",
        text: o.text ?? "",
        button: o.button ?? "",
        later: o.later ?? "",
        action: o.action ?? "close",
        url: isHttps(o.url ?? "") ? o.url : "",
        share_text: o.share_text ?? "",
        days: o.days ?? 0,
        repeat_days: o.repeat_days ?? 0,
      };
      if (pp.action === "url" && !pp.url) continue;
      const last = Number(store.get("popups.shown." + pp.id) ?? 0);
      const due = last === 0 || (pp.repeat_days > 0 && now - last > pp.repeat_days * 86_400_000);
      if (pp.id && pp.title && due) {
        store.set("popups.shown." + pp.id, String(now));
        popup = pp;
        return;
      }
    }
  }

  function closePopup() {
    if (busy) return;
    popup = null;
    done = false;
    error = "";
  }

  async function act() {
    const p = popup;
    if (!p) return;
    if (done) return closePopup();
    switch (p.action) {
      case "trial": {
        busy = true;
        error = "";
        try {
          await api.premiumTrial("popup:" + p.id, await shell<string>("trial_device").catch(() => ""));
          done = true;
          app.loadPremium();
        } catch (e) {
          error = errText(e);
        }
        busy = false;
        return;
      }
      case "share":
        await navigator.clipboard.writeText(p.share_text).catch(() => {});
        app.run(async () => {}, t("Copied: paste it in a chat"));
        break;
      case "url":
        if (isHttps(p.url)) inTauri ? openUrl(p.url).catch(() => {}) : window.open(p.url, "_blank");
        break;
      case "premium":
        app.view = "settings";
        app.settingsSection = "premium";
        break;
      case "invite":
        referral.load();
        app.view = "settings";
        app.settingsSection = "invite";
        break;
    }
    closePopup();
  }

  function closeWhatsNew() {
    sheets.whatsNew = false;
    sheets.all = false;
    store.set("seenVersion", version);
  }
</script>

{#if sheets.whatsNew && shownReleases.length}
  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
  <div class="scrim" onclick={(e) => e.target === e.currentTarget && closeWhatsNew()}>
    <div class="card" role="dialog" aria-modal="true">
      <div class="head whats">
        <img src="/icon.png" alt="" width="64" height="64" />
        <h2>{t("What's new")}</h2>
      </div>
      <div class="list">
        {#each shownReleases as r (r.version)}
          {#if shownReleases.length > 1}<div class="rel">{r.name}</div>{/if}
          {#each r.items as it (it.text)}
            <div class="item">
              <span class="ico" style="background:{it.color}">{it.icon}</span>
              <span>{t(it.text)}</span>
            </div>
          {/each}
        {/each}
      </div>
      <div class="foot">
        <button class="btn primary big wide" onclick={closeWhatsNew}>{t("Continue")}</button>
      </div>
    </div>
  </div>
{/if}

{#if popup}
  {@const p = popup}
  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
  <div class="scrim" onclick={(e) => e.target === e.currentTarget && closePopup()}>
    <div class="card" role="dialog" aria-modal="true">
      <div class="head" class:img={!!p.image}>
        {#if p.image}<img class="cover" src={mediaSrc(p.image)} alt="" />{:else}<span class="emoji">{p.emoji || "✨"}</span>{/if}
      </div>
      <div class="pbody">
        <h2>{done && p.action === "trial" ? t("Premium is on for %1 days 🎉", String(Math.max(1, p.days))) : p.title}</h2>
        {#if !done && p.text}<p>{p.text}</p>{/if}
        {#if done}<p>{t("Enjoy every Premium feature. Nothing to cancel: it simply ends.")}</p>{/if}
        {#if error}<p class="err">{error}</p>{/if}
        <button class="btn primary big wide violet" disabled={busy} onclick={act}>
          {#if busy}<Spinner size={16} />{:else}{done ? t("Great!") : p.button || t("OK")}{/if}
        </button>
        {#if !done && p.action !== "close"}<button class="later" disabled={busy} onclick={closePopup}>{p.later || t("Later")}</button>{/if}
      </div>
    </div>
  </div>
{/if}

<style>
  .scrim {
    border-radius: var(--r-frame, 0);
    overflow: hidden;
    position: fixed;
    inset: 0;
    z-index: 70;
    background: var(--scrim);
    display: flex;
    align-items: center;
    justify-content: center;
    animation: fade-in 0.2s ease-out;
  }
  .card {
    width: min(460px, calc(100vw - 40px));
    max-height: calc(100vh - 60px);
    display: flex;
    flex-direction: column;
    border-radius: 26px;
    overflow: hidden;
    background: var(--card);
    border: 0.5px solid var(--glass-border);
    box-shadow: var(--shadow);
    animation: pop-in 0.25s cubic-bezier(0.2, 0.9, 0.3, 1.1);
  }
  .head {
    height: 120px;
    display: flex;
    align-items: center;
    justify-content: center;
    background: linear-gradient(120deg, #6d5bff, #b04dff, #ff5a8a);
  }
  .head.img {
    height: 170px;
  }
  .cover {
    width: 100%;
    height: 100%;
    object-fit: cover;
  }
  .emoji {
    font-size: 56px;
  }
  .head.whats {
    height: auto;
    flex-direction: column;
    gap: 10px;
    padding: 28px 20px 18px;
    background:
      radial-gradient(120% 100% at 0% 0%, color-mix(in srgb, #5ac8fa 24%, transparent), transparent 60%),
      radial-gradient(120% 100% at 100% 100%, color-mix(in srgb, #5856d6 22%, transparent), transparent 60%),
      var(--card);
  }
  .head.whats img {
    border-radius: 22%;
    box-shadow: var(--shadow);
  }
  h2 {
    margin: 0;
    font-family: var(--font-display);
    font-size: 21px;
    text-align: center;
  }
  .list {
    overflow-y: auto;
    padding: 4px 22px 8px;
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  .rel {
    margin-top: 6px;
    font-size: 11px;
    font-weight: 700;
    letter-spacing: 0.04em;
    text-transform: uppercase;
    color: var(--text-2);
  }
  .item {
    display: flex;
    align-items: center;
    gap: 12px;
    font-size: 13.5px;
  }
  .ico {
    flex: none;
    width: 34px;
    height: 34px;
    border-radius: 10px;
    display: flex;
    align-items: center;
    justify-content: center;
    font-size: 17px;
  }
  .foot {
    padding: 14px 22px 22px;
  }
  .pbody {
    padding: 22px;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 10px;
    text-align: center;
  }
  .pbody p {
    margin: 0;
    color: var(--text-2);
  }
  .err {
    color: var(--red) !important;
    font-size: 12px;
  }
  .wide {
    width: 100%;
    display: flex;
    justify-content: center;
    padding: 12px;
    font-size: 14px;
  }
  .violet {
    background: #7b5cff;
  }
  .later {
    color: var(--text-2);
    padding: 6px 12px;
    border-radius: 8px;
  }
  .later:hover {
    background: var(--hover);
  }
</style>
