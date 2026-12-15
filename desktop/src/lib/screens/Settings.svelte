<script lang="ts">
  import { setZoom, ui, ZOOMS } from "../ui/zoom.svelte";
  import Select from "../ui/Select.svelte";
  import { getVersion } from "@tauri-apps/api/app";
  import { version as bundledVersion } from "../../../package.json";
  import { ask } from "@tauri-apps/plugin-dialog";
  import { openUrl } from "@tauri-apps/plugin-opener";
  import { api, ghost as loadGhost, setGhost, type Ghost } from "../engine/models";
  import { networkName } from "../engine/networks";
  import { inTauri, parse, shell } from "../engine/transport";
  import { LANGS, lang, setLang, t, tk } from "../i18n";
  import { app } from "../state/app.svelte";
  import { toast } from "../state/toast.svelte";
  import Segmented from "../ui/Segmented.svelte";
  import Switch from "../ui/Switch.svelte";
  import NetworkGlyph from "../ui/NetworkGlyph.svelte";
  import PaintBrush from "phosphor-svelte/lib/PaintBrush";
  import Ghost_ from "phosphor-svelte/lib/Ghost";
  import Crown from "phosphor-svelte/lib/Crown";
  import HardDrives from "phosphor-svelte/lib/HardDrives";
  import Info from "phosphor-svelte/lib/Info";
  import Bell from "phosphor-svelte/lib/Bell";
  import ChartBar from "phosphor-svelte/lib/ChartBar";
  import Bug from "phosphor-svelte/lib/Bug";
  import Gear from "phosphor-svelte/lib/Gear";
  import Subtitles from "phosphor-svelte/lib/Subtitles";
  import Briefcase from "phosphor-svelte/lib/Briefcase";
  import ProSettings from "./ProSettings.svelte";
  import TranscribeModels from "./TranscribeModels.svelte";
  import { transcripts } from "../state/transcripts.svelte";
  import Invite from "./Invite.svelte";
  import FocusSettings from "./FocusSettings.svelte";
  import { showWhatsNew } from "./Sheets.svelte";
  import Gift from "phosphor-svelte/lib/Gift";
  import Moon from "phosphor-svelte/lib/Moon";
  import Flask from "phosphor-svelte/lib/Flask";
  import Sparkle from "phosphor-svelte/lib/Sparkle";
  import Modal from "../ui/Modal.svelte";
  import { updates } from "../state/updates.svelte";

  type Section = "general" | "appearance" | "notifications" | "focus" | "privacy" | "premium" | "invite" | "tools" | "transcribe" | "stats" | "storage" | "labs" | "help" | "about";
  let section = $state<Section>("general");
  // Another screen asks for a section (Premium, for a feature that needs it).
  $effect(() => {
    const want = app.settingsSection;
    if (want) {
      section = want as Section;
      app.settingsSection = null;
    }
  });

  const SECTIONS: { id: Section; label: string; icon: any; color: string }[] = [
    { id: "general", label: tk("General"), icon: Gear, color: "#8E8E93" },
    { id: "appearance", label: tk("Appearance"), icon: PaintBrush, color: "#007AFF" },
    { id: "notifications", label: tk("Notifications"), icon: Bell, color: "#FF3B30" },
    { id: "focus", label: tk("Focus"), icon: Moon, color: "#5E5CE6" },
    { id: "privacy", label: tk("Ghost mode"), icon: Ghost_, color: "#5856D6" },
    { id: "premium", label: tk("Premium"), icon: Crown, color: "#FF9500" },
    { id: "invite", label: tk("Invite friends"), icon: Gift, color: "#FF2D55" },
    { id: "tools", label: tk("Tools"), icon: Briefcase, color: "#5E5CE6" },
    { id: "transcribe", label: tk("Voice message transcription"), icon: Subtitles, color: "#AF52DE" },
    { id: "stats", label: tk("Statistics"), icon: ChartBar, color: "#34C759" },
    { id: "storage", label: tk("Storage"), icon: HardDrives, color: "#30B0C7" },
    { id: "labs", label: tk("Labs"), icon: Flask, color: "#AF52DE" },
    { id: "help", label: tk("Send a report"), icon: Bug, color: "#FF2D55" },
    { id: "about", label: tk("About"), icon: Info, color: "#8E8E93" },
  ];

  let ghost = $state<Ghost>({ read: false, typing: false, online: false, stories: false, view_once: false });
  let version = $state(bundledVersion);
  let dataDir = $state("");
  let key = $state("");
  let purgeDays = $state(90);
  let report = $state("");
  let stats = $state<any>(null);
  // Labs: features being tested (the engine's, each with a switch).
  let labs = $state<Record<string, boolean>>({});
  const LAB_TEXTS: Record<string, [string, string]> = {
    messenger_backup: [
      tk("Restore Messenger chats with your PIN"),
      tk("At login, your Messenger PIN brings back older encrypted chats. Wrong tries may lock the backup."),
    ],
    instagram_native: [
      tk("Log in to Instagram as its Android app"),
      tk("Your Instagram account runs the way Instagram's Android app does. For now only messages: reading them, and sending texts."),
    ],
  };
  $effect(() => {
    if (section === "labs") api.labs().then((s) => (labs = parse(s, {})));
  });
  async function setLab(name: string, on: boolean) {
    const ok = await app.run(() => api.setLab(name, on).then(() => true));
    if (ok) labs = { ...labs, [name]: on };
    else labs = { ...labs };
  }
  // Snapchat Plus: what the app keeps saved in Snapchat chats by itself.
  let snapSave = $state<any>(null);
  let hasSnap = $derived(app.connected.some((n) => n.id === "snapchat"));
  $effect(() => {
    if (section === "general" && hasSnap) api.snapAutoSave().then((s) => (snapSave = parse(s, null)));
  });
  function setSnapSave(k: string, v: boolean) {
    snapSave = { ...snapSave, [k]: v };
    app.run(() => api.setSnapAutoSave(JSON.stringify(snapSave)));
  }
  let statDays = $state(30);

  // Start at login (the system's own list of apps that start with it, kept by the shell).
  let autostart = $state<boolean | null>(null);
  $effect(() => {
    if (section === "general" && inTauri) shell<boolean>("autostart_get").then((v) => (autostart = !!v), () => (autostart = null));
  });
  async function setAutostart(on: boolean) {
    const now = await app.run(() => shell<boolean>("autostart_set", { on }));
    autostart = now === undefined ? !on : !!now;
  }

  // Updates (About): checked here on demand, at start and daily while the switch is on.
  let updateNote = $state("");
  function setAutoUpdate(on: boolean) {
    pref("autoUpdate", on);
    updates.setAuto(on);
  }
  async function checkNow() {
    updateNote = "";
    try {
      const found = await updates.check();
      updateNote = found ? "" : t("You have the latest version.");
    } catch (e) {
      updateNote = String((e as Error)?.message ?? e);
    }
  }

  // The licences of the libraries Mosaik is made with (bundled with the app).
  let notices = $state<string | null>(null);
  async function showNotices() {
    const text = await app.run(() => shell<string>("third_party_notices"));
    if (text) notices = text;
  }

  let previews = $state(true);
  $effect(() => {
    loadGhost().then((g) => (ghost = g));
    api.linkPreviews().then((v) => (previews = !!v)).catch(() => {});
    if (inTauri) getVersion().then((v) => (version = v)).catch(() => {});
    shell<string>("engine_data_dir").then((d) => (dataDir = d ?? ""));
    app.loadPremium();
  });

  $effect(() => {
    if (section === "stats") api.activityStats(statDays, "{}").then((s) => (stats = parse(s, null)));
  });

  function saveGhost() {
    app.run(() => setGhost(ghost));
  }

  function pref<K extends keyof typeof app.prefs>(k: K, v: (typeof app.prefs)[K]) {
    app.prefs[k] = v;
    app.savePrefs();
  }

  async function purge() {
    if (!(await ask(t("Delete media older than %1 days", purgeDays) + " ?", { kind: "warning" }))) return;
    const n = await api.purgeMedia(purgeDays);
    toast(t("%1 files deleted", n));
  }

  let tgId = $state("");
  let tgHash = $state("");
  let ideaKind = $state("feature");
  let idea = $state("");
  let ideaNote = $state("");
  async function sendIdea() {
    const ok = await app.run(() => api.suggest(ideaKind, idea.trim(), ideaNote.trim()));
    if (ok !== undefined) {
      toast(t("Thanks! Your idea was sent."));
      idea = ideaNote = "";
    }
  }

  async function sendReport() {
    if (!report.trim()) return;
    const ref = await app.run(() => api.sendReport(report, "", `desktop ${version} ${navigator.userAgent}`));
    if (ref) {
      toast(`✓ ${ref}`);
      report = "";
    }
  }

  let p = $derived(app.premium as any);

  // ---- Premium: plans, Stripe's page, the payment claimed back as this computer's licence ----
  type Plan = {
    id: string; tier: string; period: string; amount: number; currency: string; trialDays: number;
    /** An offer on the first paid month (the server's PROMO, e.g. Christmas). */
    promo?: { name: string; percent: number; firstAmount: number; until: number; title?: Record<string, string>; months?: number };
  };
  let plans = $state<Plan[]>([]);
  let period = $state("monthly");
  let busy = $state("");
  const PENDING = "mosaik.pendingCheckout";
  let pending = $state(readPending());
  function readPending(): string {
    try {
      const o = JSON.parse(localStorage.getItem(PENDING) ?? "null");
      return o && Date.now() - o.at < 24 * 3600_000 ? o.session : "";
    } catch {
      return "";
    }
  }
  function setPending(session: string) {
    pending = session;
    try {
      if (session) localStorage.setItem(PENDING, JSON.stringify({ session, at: Date.now() }));
      else localStorage.removeItem(PENDING);
    } catch {}
  }
  $effect(() => {
    // The engine asks the licence server (this install's ID in the request's body).
    if (section !== "premium" || !p.plans) return;
    api.premiumRequest("/plans", "{}")
      .then((b) => (plans = parse<any>(b, {}).plans ?? []))
      .catch(() => (plans = []));
  });
  // Back in the app after paying: the payment becomes this computer's licence.
  $effect(() => {
    if (!pending) return;
    const f = () => claim(pending, true);
    window.addEventListener("focus", f);
    return () => window.removeEventListener("focus", f);
  });
  const tierName = (tier: string) => (tier === "plus" ? "Plus" : tier === "privacy" ? t("Extra Privacy") : "Premium");
  const promoOn = (pl: Plan) => !!pl.promo && pl.promo.firstAmount < pl.amount && pl.promo.until * 1000 > Date.now();
  /** The badge's title: the server's in the app's language, else in English, else our own text. */
  const promoTitle = (pl: Plan) => {
    const own = (v?: string) => (typeof v === "string" ? v.trim().slice(0, 40) : "");
    return own(pl.promo!.title?.[lang]) || own(pl.promo!.title?.en) ||
      (pl.promo!.name === "christmas" ? t("Christmas offer") : t("Special offer"));
  };
  const promoText = (pl: Plan) => {
    const first = price({ ...pl, amount: pl.promo!.firstAmount });
    const months = Math.min(12, Math.max(1, Math.floor(pl.promo!.months || 1)));
    return months > 1
      ? t("%1 a month for the first %2 months, then %3 a month.", first, months, price(pl))
      : t("%1 the first month, then %2 a month.", first, price(pl));
  };
  const price = (pl: Plan) => new Intl.NumberFormat(undefined, { style: "currency", currency: (pl.currency || "eur").toUpperCase() }).format((pl.amount || 0) / 100);
  async function buy(plan: string) {
    busy = t("Opening the payment page…");
    const url = await app.run(() => api.premiumCheckout(plan));
    busy = "";
    if (!url) return;
    const sid = /cs_(?:test|live)_[A-Za-z0-9]+/.exec(url)?.[0];
    if (sid) setPending(sid);
    openUrl(url);
  }
  async function claim(session: string, quiet = false) {
    if (!session || busy) return;
    busy = t("Unlocking premium…");
    try {
      await api.premiumClaim(session);
      setPending("");
      await app.loadPremium();
    } catch (e) {
      if (!quiet) app.run(() => Promise.reject(e));
    } finally {
      busy = "";
    }
  }
  /** A licence key, or a beta code (a free trial, once per computer). */
  async function activate() {
    const k = key.trim();
    if (/^[A-Z0-9]{4,12}(-[A-Z0-9]{2,8})?$/i.test(k) && k.length <= 16) {
      const device = await shell<string>("trial_device").catch(() => "");
      const ok = await app.run(() => api.premiumTrial(k.toUpperCase(), device));
      if (ok !== undefined) {
        key = "";
        app.loadPremium();
        return;
      }
    }
    const ok = await app.run(() => api.premiumActivate(k));
    if (ok !== undefined) key = "";
    app.loadPremium();
  }
  let maxBar = $derived(stats ? Math.max(1, ...((stats.days ?? []) as any[]).map((d: any) => (d.in ?? 0) + (d.out ?? 0))) : 1);
</script>

<div class="page">
  <nav class="side">
    <h1>{t("Settings")}</h1>
    {#each SECTIONS as s (s.id)}
      <button class="nav" class:on={section === s.id} title={t(s.label)} onclick={() => (section = s.id)}>
        <span class="squircle" style="background:{s.color}"><s.icon size={15} weight="fill" /></span>
        <span class="label">{t(s.label)}</span>
      </button>
    {/each}
  </nav>

  <div class="body fold">
    {#if section === "general"}
      <h2>{t("General")}</h2>
      <div class="group">
        <div class="row">
          <span class="grow">{t("Language")}</span>
          <Select value={LANGS.some((l) => l.id === lang) ? lang : "en"} label={t("Language")} onchange={setLang} options={LANGS.map((l) => ({ value: l.id, label: l.label }))} />
        </div>
        <div class="row">
          <span class="grow">{t("Interface size")}<br /><span class="sub">{t("Also Ctrl + and Ctrl −, Ctrl 0 for the usual size.")}</span></span>
          <Select value={ui.zoom} label={t("Interface size")} onchange={setZoom} options={ZOOMS.map((z) => ({ value: z, label: Math.round(z * 100) + " %" }))} />
        </div>
        <div class="row">
          <span class="grow">{t("Enter sends the message")}<br /><span class="sub">{t("Shift+Enter for a new line")}</span></span>
          <Switch checked={app.prefs.enterSends} onchange={(v) => pref("enterSends", v)} />
        </div>
        {#if inTauri && autostart !== null}
          <div class="row">
            <span class="grow">{t("Start with the computer")}<br /><span class="sub">{t("In the system tray, without its window.")}</span></span>
            <Switch checked={autostart} onchange={setAutostart} />
          </div>
        {/if}
        <div class="row">
          <span class="grow">{t("Snaps in “All”")}<br /><span class="sub">{t("Their unread count and their notifications.")}</span></span>
          <Switch checked={app.prefs.snapsInAll} onchange={(v) => pref("snapsInAll", v)} />
        </div>
      </div>
      <div class="section-title">{t("Networks shown in the sidebar")}</div>
      <div class="group">
        {#each app.connected as n (n.id)}
          <div class="row">
            <NetworkGlyph network={n.id} size={22} />
            <span class="grow">{networkName(n.id)}</span>
            <Switch
              checked={!app.prefs.hiddenNetworks.includes(n.id)}
              onchange={(v) => pref("hiddenNetworks", v ? app.prefs.hiddenNetworks.filter((x) => x !== n.id) : [...app.prefs.hiddenNetworks, n.id])}
            />
          </div>
        {/each}
      </div>
      {#if hasSnap && snapSave}
        <div class="section-title">{t("Snapchat: save in chat automatically")}</div>
        <div class="group">
          <div class="row">
            <span class="grow">{t("Save messages by themselves")}<br /><span class="sub">{t("Like tapping Save in chat on each one, so they don't disappear.")}</span></span>
            <Switch checked={!!snapSave.on} onchange={(v) => setSnapSave("on", v)} />
          </div>
          {#if snapSave.on}
            {#each [["text", tk("Texts")], ["photos", tk("Photos")], ["videos", tk("Videos")], ["audio", tk("Voice notes")], ["snaps", tk("Snaps (once opened)")], ["mine", tk("My own messages too")]] as [k, label] (k)}
              <div class="row"><span class="grow">{t(label)}</span><Switch checked={!!snapSave[k]} onchange={(v) => setSnapSave(k, v)} /></div>
            {/each}
          {/if}
        </div>
      {/if}
    {:else if section === "focus"}
      <h2>{t("Focus")}</h2>
      <FocusSettings />
    {:else if section === "invite"}
      <h2>{t("Invite friends")}</h2>
      <Invite />
    {:else if section === "labs"}
      <h2>{t("Labs")}</h2>
      <p class="note dim">{t("Features being tested: they may not work perfectly.")}</p>
      <div class="group">
        <div class="row">
          <span class="grow">{t("Experimental networks")}<br /><span class="sub">{t("Show more networks (LinkedIn…). They are less tested.")}</span></span>
          <Switch checked={app.prefs.experimentalNetworks} onchange={(v) => pref("experimentalNetworks", v)} />
        </div>
        {#each Object.keys(labs).filter((k) => LAB_TEXTS[k]) as k (k)}
          <div class="row">
            <span class="grow">{t(LAB_TEXTS[k][0])}<br /><span class="sub">{t(LAB_TEXTS[k][1])}</span></span>
            <Switch checked={labs[k]} onchange={(v) => setLab(k, v)} />
          </div>
        {/each}
      </div>
    {:else if section === "appearance"}
      <h2>{t("Appearance")}</h2>
      <div class="group">
        <div class="row">
          <span class="grow">{t("Theme")}</span>
          <Segmented
            value={app.prefs.theme}
            options={[
              { id: "auto", label: t("Automatic") },
              { id: "light", label: t("Light") },
              { id: "dark", label: t("Dark") },
            ]}
            onchange={(v) => pref("theme", v as any)}
          />
        </div>
        <div class="row">
          <span class="grow">{t("Wallpaper")}</span>
          <div class="walls">
            {#each ["none", "tahoe", "dusk", "mint"] as w}
              <button class="wall w-{w}" class:on={app.prefs.wallpaper === w} aria-label={w} onclick={() => pref("wallpaper", w as any)}></button>
            {/each}
          </div>
        </div>
        <div class="row">
          <span class="grow">{t("Apply Mosaik style everywhere")}<br /><span class="sub">{t("Off, each network's chats look like its own app.")}</span></span>
          <Switch checked={app.prefs.mosaikEverywhere} onchange={(v) => pref("mosaikEverywhere", v)} />
        </div>
      </div>
    {:else if section === "notifications"}
      <h2>{t("Notifications")}</h2>
      <div class="group">
        <div class="row">
          <span class="grow">{t("Show message previews in notifications")}</span>
          <Switch checked={app.prefs.previews} onchange={(v) => pref("previews", v)} />
        </div>
      </div>
      <p class="note dim">{t("Closing the window keeps Mosaik in the system tray: messages keep coming.")}</p>
    {:else if section === "privacy"}
      <h2>{t("Ghost mode")}</h2>
      <p class="note dim">{t("Read and watch without others knowing. Each chat can also have its own ghost mode (right-click the chat).")}</p>
      <div class="group">
        <div class="row"><span class="grow">{t("Hide read receipts")}</span><Switch bind:checked={ghost.read} onchange={saveGhost} /></div>
        <div class="row"><span class="grow">{t("Hide typing")}</span><Switch bind:checked={ghost.typing} onchange={saveGhost} /></div>
        <div class="row"><span class="grow">{t("Hide online status")}</span><Switch bind:checked={ghost.online} onchange={saveGhost} /></div>
        <div class="row"><span class="grow">{t("Watch stories secretly")}</span><Switch bind:checked={ghost.stories} onchange={saveGhost} /></div>
        <div class="row"><span class="grow">{t("Open view-once secretly")}</span><Switch bind:checked={ghost.view_once} onchange={saveGhost} /></div>
      </div>
      <h2>{t("Link previews")}</h2>
      <p class="note dim">{t("A link's preview is made by opening the link from your device, which the site can see. Off: no preview is made for the links you send, on any network.")}</p>
      <div class="group">
        <div class="row"><span class="grow">{t("Link previews")}</span><Switch bind:checked={previews} onchange={() => app.run(() => api.setLinkPreviews(previews))} /></div>
      </div>
    {:else if section === "premium"}
      <h2>{t("Mosaik Premium")}</h2>
      <div class="premium-card" class:active={p.active}>
        <Crown size={34} weight="fill" />
        <div>
          <div class="ptitle">{p.active ? t("Active") : t("Not active")}{p.tier ? ` · ${p.tier}` : ""}</div>
          <div class="sub">
            {#if p.plan === "privacy_christmas"}
              {t("Christmas gift · Extra Privacy until %1. Your analytics setting stays the same.", new Date(p.expires * 1000).toLocaleString())}
            {:else}
              {[p.plan, p.expires ? new Date(p.expires * 1000).toLocaleDateString() : "", p.reason === "development build" ? t("Development build") : p.reason].filter(Boolean).join(" · ")}
            {/if}
          </div>
        </div>
      </div>
      {#if plans.length && (!p.active || (p.plan === "privacy_christmas" && !p.key))}
        <Segmented
          bind:value={period}
          options={[
            { id: "monthly", label: t("Monthly") },
            { id: "yearly", label: t("Yearly") },
          ]}
        />
        <div class="plans">
          {#each plans.filter((x) => x.period === period || !x.period) as pl (pl.id)}
            <div class="plan">
              <div class="pname">{tierName(pl.tier)}</div>
              <!-- With an offer: its price, the usual one struck through beside it. -->
              <div class="price">
                {#if promoOn(pl)}<span class="now">{price({ ...pl, amount: pl.promo!.firstAmount })}</span> <s class="was">{price(pl)}</s>{:else}{price(pl)}{/if}<span class="dim">{pl.period === "yearly" ? " / " + t("year") : pl.period === "monthly" ? " / " + t("month") : ""}</span>
              </div>
              {#if promoOn(pl)}
                <div><span class="promo">{promoTitle(pl)}{pl.promo!.percent ? ` · -${pl.promo!.percent} %` : ""}</span></div>
                <div class="small">{promoText(pl)}</div>
              {/if}
              {#if pl.trialDays}<div class="dim small">{t("%1 days free", pl.trialDays)}</div>{/if}
              <button class="btn primary" disabled={!!busy} onclick={() => buy(pl.id)}>{t("Subscribe")}</button>
            </div>
          {/each}
        </div>
      {/if}
      {#if busy}<p class="dim">{busy}</p>{/if}
      {#if pending}
        <div class="group">
          <div class="row">
            <span class="grow">{t("Paid in the browser? Unlock Premium here.")}</span>
            <button class="btn primary" onclick={() => claim(pending)}>{t("Unlock")}</button>
          </div>
        </div>
      {/if}
      <div class="group">
        <div class="row">
          <input class="field grow" placeholder={t("Licence key or beta code")} bind:value={key} />
          <button class="btn primary" disabled={!key.trim()} onclick={activate}>{t("Activate")}</button>
        </div>
        {#if p.plans && !plans.length}
          <button class="row clickable link" onclick={() => openUrl(p.plans)}>{t("Buy Premium")}</button>
        {/if}
        {#if p.active && p.key}
          <button class="row clickable danger" onclick={() => app.run(() => api.premiumForget()).then(() => app.loadPremium())}>{t("Forget this licence")}</button>
        {/if}
      </div>
    {:else if section === "tools"}
      <ProSettings />
    {:else if section === "transcribe"}
      <h2>{t("Voice message transcription")}</h2>
      {#if !app.premium.premium}<p class="dim">{t("Transcription is a Premium feature")}</p>{/if}
      <TranscribeModels />
      <div class="actions"><button class="btn" onclick={() => transcripts.forget()}>{t("Forget transcripts")}</button></div>
    {:else if section === "stats"}
      <h2>{t("Statistics")}</h2>
      <Segmented
        value={String(statDays)}
        options={[
          { id: "7", label: t("7 d") },
          { id: "30", label: t("30 d") },
          { id: "90", label: t("90 d") },
        ]}
        onchange={(v) => (statDays = +v)}
      />
      {#if stats}
        <div class="kpis">
          <div class="kpi"><span class="k">{(stats.days ?? []).reduce((a: number, d: any) => a + (d.in ?? 0), 0)}</span><span class="sub">{t("Received")}</span></div>
          <div class="kpi"><span class="k">{(stats.days ?? []).reduce((a: number, d: any) => a + (d.out ?? 0), 0)}</span><span class="sub">{t("Sent (stats)")}</span></div>
          <div class="kpi"><span class="k">{stats.answer_ms ? Math.round(stats.answer_ms / 60000) + " min" : "—"}</span><span class="sub">{t("Median reply time")}</span></div>
        </div>
        <div class="chart">
          {#each stats.days ?? [] as d}
            <div class="col" title="{d.day}: {d.in} / {d.out}">
              <span class="b out" style="height:{((d.out ?? 0) / maxBar) * 100}%"></span>
              <span class="b in" style="height:{((d.in ?? 0) / maxBar) * 100}%"></span>
            </div>
          {/each}
        </div>
        <div class="legend"><span class="sw in"></span>{t("Received")} <span class="sw out"></span>{t("Sent (stats)")}</div>
        <div class="group">
          {#each stats.networks ?? [] as n}
            <div class="row"><NetworkGlyph network={n.network} size={20} /><span class="grow">{networkName(n.network)}</span><span class="sub">{n.in} ↓ · {n.out} ↑</span></div>
          {/each}
        </div>
      {/if}
    {:else if section === "storage"}
      <h2>{t("Storage")}</h2>
      <div class="group">
        <div class="row">
          <span class="grow">{t("Data folder")}<br /><span class="sub mono">{dataDir}</span></span>
          <button class="btn" onclick={() => shell("reveal_data_dir").catch(() => {})}>{t("Show in folder")}</button>
        </div>
        <div class="row">
          <span class="grow">{t("Free up space")}</span>
          <Select bind:value={purgeDays} options={[30, 90, 180, 365].map((d) => ({ value: d, label: t("%1 days", d) }))} />
          <button class="btn danger" onclick={purge}>{t("Delete")}</button>
        </div>
      </div>

      <h2 class="sub-h">{t("Advanced")}</h2>
      <div class="group">
        <div class="row">
          <span class="grow">{t("Reconnect every network")}<br /><span class="sub">{t("When messages stop arriving")}</span></span>
          <button class="btn" onclick={() => app.run(() => api.resetConnections(), "✓")}>{t("Reconnect")}</button>
        </div>
        <div class="row">
          <span class="grow">{t("Forget transcripts")}</span>
          <button class="btn danger" onclick={() => app.run(() => api.forgetTranscripts(), "✓")}>{t("Forget")}</button>
        </div>
        <div class="row">
          <span class="grow">{t("Erase what Mosaik's server collected")}<br /><span class="sub">{t("Reports and ideas sent from this computer")}</span></span>
          <button class="btn danger" onclick={() => app.run(() => api.eraseCollected(), "✓")}>{t("Erase")}</button>
        </div>
      </div>
      <div class="group">
        <div class="row"><span class="grow">{t("Your own Telegram app")}<br /><span class="sub">{t("API ID and hash from my.telegram.org, instead of Mosaik's")}</span></span></div>
        <div class="row">
          <input class="field api-id" placeholder="API ID" bind:value={tgId} />
          <input class="field grow" placeholder="API hash" bind:value={tgHash} />
          <button class="btn" disabled={!tgId.trim() || !tgHash.trim()} onclick={() => app.run(() => api.setTelegramApp(tgId.trim(), tgHash.trim()), "✓").then(() => app.loadNetworks())}>{t("Save")}</button>
        </div>
      </div>
    {:else if section === "help"}
      <h2>{t("Send a report")}</h2>
      <p class="note dim">{t("Describe the problem: the report goes to Mosaik anonymised, with a reference to quote if you write to us.")}</p>
      <textarea class="field area" rows="6" bind:value={report}></textarea>
      <div class="actions"><button class="btn primary" disabled={!report.trim()} onclick={sendReport}>{t("Send")}</button></div>

      <h2 class="sub-h">{t("Suggest an idea")}</h2>
      <Segmented
        bind:value={ideaKind}
        options={[
          { id: "feature", label: t("A feature") },
          { id: "network", label: t("A network") },
        ]}
      />
      <input class="field" placeholder={ideaKind === "network" ? t("Which network?") : t("What should Mosaik do?")} bind:value={idea} />
      <textarea class="field area" rows="3" placeholder={t("Anything to add (optional)")} bind:value={ideaNote}></textarea>
      <div class="actions"><button class="btn primary" disabled={!idea.trim()} onclick={sendIdea}>{t("Send")}</button></div>
    {:else if section === "about"}
      <div class="about">
        <img src="/icon.png" alt="" width="96" height="96" />
        <h2>Mosaik</h2>
        <p class="dim">{t("Version %1", version || "dev")}</p>
        <button class="btn" onclick={showWhatsNew}><Sparkle size={15} weight="fill" /> {t("What's new")}</button>
        <p class="dim">{t("Mosaik puts all your chats in one inbox. Everything runs on this computer: no server in between.")}</p>
        <p class="dim small">PolyForm Shield 1.0.0 · {t("Mosaik is not affiliated with or endorsed by Meta, WhatsApp, Instagram, Telegram, Discord, Signal, Snap, TikTok or LinkedIn.")}</p>
      </div>
      <div class="group about-group">
        {#if updates.supported}
          <div class="row">
            <span class="grow">{t("Check for updates automatically")}<br /><span class="sub">{t("Updates install only when you restart for them.")}</span></span>
            <Switch checked={app.prefs.autoUpdate} onchange={setAutoUpdate} />
          </div>
          <div class="row">
            <span class="grow">
              {#if updates.ready}{t("Update available: %1", updates.ready.version)}{:else if updates.checking}{t("Checking for updates…")}{:else}{updateNote || t("Check for updates")}{/if}
            </span>
            {#if updates.ready}
              <button class="btn primary" onclick={() => app.run(() => updates.install())}>{t("Restart")}</button>
            {:else}
              <button class="btn" disabled={updates.checking} onclick={checkNow}>{t("Check for updates")}</button>
            {/if}
          </div>
        {:else if inTauri}
          <div class="row"><span class="grow dim">{t("This version of Mosaik is updated where it was installed from.")}</span></div>
        {/if}
        <div class="row">
          <span class="grow">{t("Third-party licences")}</span>
          <button class="btn" onclick={showNotices}>{t("Open")}</button>
        </div>
      </div>
    {/if}
  </div>
</div>

{#if notices !== null}
  <Modal onclose={() => (notices = null)} title={t("Third-party licences")} width={720}>
    <pre class="notices">{notices}</pre>
    {#snippet footer()}
      <button class="btn" onclick={() => (notices = null)}>{t("Close")}</button>
    {/snippet}
  </Modal>
{/if}

<style>
  .page {
    flex: 1;
    display: flex;
    min-height: 0;
    container-type: inline-size;
  }
  .side {
    width: 220px;
    flex: none;
    padding: 46px 10px 16px;
    display: flex;
    flex-direction: column;
    gap: 2px;
    overflow-y: auto;
  }
  .side h1 {
    font-family: var(--font-display);
    font-size: 24px;
    margin: 0 10px 12px;
  }
  .nav {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 6px 10px;
    border-radius: 9px;
    text-align: left;
    font-size: 13px;
  }
  .nav:hover {
    background: var(--hover);
  }
  .nav.on {
    background: var(--fill-strong);
    font-weight: 500;
  }
  .body {
    flex: 1;
    overflow-y: auto;
    padding: 46px 28px 28px;
    max-width: 680px;
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  h2 {
    font-size: 20px;
    margin: 0 0 4px;
  }
  .note {
    margin: 0;
    font-size: 12.5px;
  }
  .sel {
    width: auto;
    padding: 5px 28px 5px 10px;
  }
  .api-id {
    width: 120px;
    flex: none;
  }
  .walls {
    display: flex;
    gap: 8px;
  }
  .wall {
    width: 38px;
    height: 26px;
    border-radius: 7px;
    box-shadow: inset 0 0 0 1px var(--separator);
  }
  .wall.on {
    box-shadow: 0 0 0 2px var(--blue);
  }
  .w-none {
    background: var(--window);
  }
  .w-tahoe {
    background: linear-gradient(135deg, #5856d6, #5ac8fa);
  }
  .w-dusk {
    background: linear-gradient(135deg, #ff2d55, #ff9500);
  }
  .w-mint {
    background: linear-gradient(135deg, #30b0c7, #34c759);
  }
  .sub-h {
    margin-top: 22px;
  }
  .plans {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(170px, 1fr));
    gap: 10px;
    margin: 12px 0;
  }
  .plan {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 14px;
    border-radius: 14px;
    background: var(--card);
  }
  .pname {
    font-weight: 700;
  }
  .promo {
    display: inline-block;
    padding: 3px 10px;
    border-radius: 99px;
    background: var(--blue);
    color: #fff;
    font-size: 12px;
    font-weight: 700;
  }
  .price .now {
    color: var(--blue);
  }
  .price .was {
    font-size: 15px;
    font-weight: 500;
    color: var(--text-3);
  }
  .price {
    font-size: 20px;
    font-weight: 700;
  }
  .small {
    font-size: 12px;
  }
  .premium-card {
    display: flex;
    align-items: center;
    gap: 14px;
    padding: 16px 18px;
    border-radius: 16px;
    background: var(--card);
    color: var(--text-3);
  }
  .premium-card.active {
    background: linear-gradient(135deg, #ff9500, #ff2d55);
    color: #fff;
  }
  .premium-card.active .sub {
    color: rgba(255, 255, 255, 0.85);
  }
  .ptitle {
    font-weight: 700;
    font-size: 15px;
    color: inherit;
    text-transform: capitalize;
  }
  .premium-card:not(.active) .ptitle {
    color: var(--text);
  }
  .link {
    color: var(--blue);
    width: 100%;
    text-align: left;
  }
  .danger:not(.btn) {
    color: var(--red);
    width: 100%;
    text-align: left;
  }
  .mono {
    font-family: ui-monospace, monospace;
    font-size: 11px;
    word-break: break-all;
  }
  .area {
    resize: vertical;
    font-size: 13.5px;
  }
  .actions {
    display: flex;
    justify-content: flex-end;
  }
  .about {
    display: flex;
    flex-direction: column;
    align-items: center;
    text-align: center;
    gap: 4px;
    padding-top: 20px;
  }
  .about img {
    border-radius: 22%;
    box-shadow: var(--shadow);
    margin-bottom: 8px;
  }
  .about p {
    margin: 2px 0;
    max-width: 440px;
  }
  .small {
    font-size: 11px;
  }
  .about-group {
    margin-top: 18px;
  }
  .notices {
    margin: 0;
    max-height: 64vh;
    overflow: auto;
    font-size: 11px;
    line-height: 1.45;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    user-select: text;
  }
  .kpis {
    display: grid;
    grid-template-columns: repeat(3, 1fr);
    gap: 10px;
  }
  .kpi {
    background: var(--card);
    border-radius: 14px;
    padding: 12px 14px;
    display: flex;
    flex-direction: column;
  }
  .k {
    font-size: 22px;
    font-weight: 700;
    font-variant-numeric: tabular-nums;
  }
  .chart {
    display: flex;
    align-items: flex-end;
    gap: 2px;
    height: 120px;
    padding: 10px;
    border-radius: 14px;
    background: var(--card);
  }
  .col {
    flex: 1;
    display: flex;
    flex-direction: column-reverse;
    height: 100%;
    gap: 1px;
  }
  .b {
    display: block;
    border-radius: 2px;
    min-height: 0;
  }
  .b.in,
  .sw.in {
    background: var(--blue);
  }
  .b.out,
  .sw.out {
    background: var(--green);
  }
  .legend {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 12px;
    color: var(--text-2);
  }
  .sw {
    width: 10px;
    height: 10px;
    border-radius: 3px;
    display: inline-block;
    margin-left: 8px;
  }
  /* Little room: the sections as icons only, the room left to the settings themselves. */
  @container (max-width: 720px) {
    .side {
      width: 58px;
      padding-left: 8px;
      padding-right: 8px;
    }
    .side h1,
    .nav .label {
      display: none;
    }
    .nav {
      justify-content: center;
      padding: 7px 0;
    }
  }
</style>
