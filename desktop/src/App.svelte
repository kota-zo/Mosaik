<script lang="ts">
  import { onMount } from "svelte";
  import { getCurrentWindow } from "@tauri-apps/api/window";
  import { inTauri } from "./lib/engine/transport";
  import { app } from "./lib/state/app.svelte";
  import { t } from "./lib/i18n";
  import Sidebar from "./lib/screens/Sidebar.svelte";
  import Conversation from "./lib/screens/Conversation.svelte";
  import Accounts from "./lib/screens/Accounts.svelte";
  import Settings from "./lib/screens/Settings.svelte";
  import Stories from "./lib/screens/Stories.svelte";
  import Modals from "./lib/screens/Modals.svelte";
  import ExtraModals from "./lib/screens/ExtraModals.svelte";
  import CallOverlay from "./lib/screens/CallOverlay.svelte";
  import Modal from "./lib/ui/Modal.svelte";
  import ProModals from "./lib/screens/ProModals.svelte";
  import TranscribeModels from "./lib/screens/TranscribeModels.svelte";
  import { transcripts } from "./lib/state/transcripts.svelte";
  import SnapPlayer from "./lib/screens/chat/SnapPlayer.svelte";
  import ContextMenu from "./lib/ui/ContextMenu.svelte";
  import Toasts from "./lib/ui/Toasts.svelte";
  import Spinner from "./lib/ui/Spinner.svelte";
  import WindowControls from "./lib/ui/WindowControls.svelte";
  import { installFold } from "./lib/ui/fold";
  import { installZoom, zoomStep } from "./lib/ui/zoom.svelte";
  import { installSmoothScroll } from "./lib/ui/smoothScroll";
  import Sheets from "./lib/screens/Sheets.svelte";
  import ChatCircleDots from "phosphor-svelte/lib/ChatCircleDots";
  import { updates } from "./lib/state/updates.svelte";
  import { clearNotifications } from "./lib/state/notify";

  import { toast } from "./lib/state/toast.svelte";

  $effect(() => {
    const plan = app.premium;
    if (app.status !== "ready" || !plan.premium || plan.plan !== "privacy_christmas") return;
    const end = Number(plan.expires) * 1000;
    const remaining = end - Date.now();
    if (!(remaining > 0)) return;
    if (!localStorage.getItem("christmas_2026")) {
      const date = new Date(end).toLocaleString(undefined, {
        timeZone: "Europe/Paris", dateStyle: "medium", timeStyle: "long",
      });
      toast(t("Christmas gift · Extra Privacy until %1. Your analytics setting stays the same.", date), "info", 7000);
      localStorage.setItem("christmas_2026", "1");
    }
    const timer = setTimeout(() => app.loadPremium(), Math.min(remaining, 2_147_483_647));
    return () => clearTimeout(timer);
  });

  onMount(() => {
    app.init();
    updates.init(app.prefs.autoUpdate);
    installFold();
    installZoom();
    installSmoothScroll();
  });

  // The window draws its own frame: rounded corners on a transparent window, except when it
  // fills the screen.
  if (inTauri) {
    const root = document.documentElement;
    root.classList.add("framed");
    const w = getCurrentWindow();
    const fit = () =>
      Promise.all([w.isMaximized(), w.isFullscreen()]).then(([m, f]) => root.classList.toggle("maximized", m || f));
    fit();
    w.onResized(fit);
  }

  // The chat on screen: its notifications leave the system's list.
  $effect(() => {
    if (app.selected && app.windowFocused && app.view === "chats") clearNotifications(app.selected);
  });

  async function restartToUpdate() {
    await app.run(() => updates.install());
  }

  // Light, dark, or the system's.
  let systemDark = $state(window.matchMedia("(prefers-color-scheme: dark)").matches);
  $effect(() => {
    const mq = window.matchMedia("(prefers-color-scheme: dark)");
    const f = (e: MediaQueryListEvent) => (systemDark = e.matches);
    mq.addEventListener("change", f);
    return () => mq.removeEventListener("change", f);
  });
  let dark = $derived(app.prefs.theme === "dark" || (app.prefs.theme === "auto" && systemDark));
  $effect(() => {
    document.documentElement.dataset.theme = dark ? "dark" : "light";
    app.dark = dark;
  });

  // Narrow window: one pane at a time, as on the phone.
  let width = $state(window.innerWidth);
  let narrow = $derived(width < 760);

  function keys(e: KeyboardEvent) {
    const mod = e.ctrlKey || e.metaKey;
    if (mod && e.key.toLowerCase() === "f") {
      e.preventDefault();
      app.view = "chats";
      document.getElementById("sidebar-search")?.focus();
    } else if (mod && e.key.toLowerCase() === "n") {
      e.preventDefault();
      app.modal = { name: "new-chat" };
    } else if (mod && (e.key === "=" || e.key === "+")) {
      e.preventDefault();
      zoomStep(1);
    } else if (mod && (e.key === "-" || e.key === "_")) {
      e.preventDefault();
      zoomStep(-1);
    } else if (mod && e.key === "0") {
      e.preventDefault();
      zoomStep(0);
    } else if (mod && e.key === ",") {
      e.preventDefault();
      app.view = "settings";
    } else if (e.key === "Escape" && !e.defaultPrevented && !typing(e.target)) {
      // Dialogs and the photo viewer close themselves on Escape: the rest goes one step back.
      const open = app.modal || document.querySelector('[aria-modal="true"], .lightbox');
      if (!open && app.goBack(narrow)) e.preventDefault();
    } else if ((e.altKey && e.key === "ArrowLeft" && !typing(e.target)) || e.key === "BrowserBack") {
      e.preventDefault();
      app.goBack(narrow);
    }
  }

  /** A field the user types in: Escape and Alt+← stay its own. */
  function typing(t: EventTarget | null): boolean {
    const el = t as HTMLElement | null;
    return !!el?.closest?.("input, textarea, [contenteditable]");
  }
</script>

<svelte:window
  bind:innerWidth={width}
  onkeydown={keys}
  onmouseup={(e) => {
    // The mouse's back button: the webview went back in its own empty history, so the
    // button seemed dead. Forward is ignored.
    if (e.button === 3) {
      e.preventDefault();
      app.goBack(narrow);
    } else if (e.button === 4) e.preventDefault();
  }}
  oncontextmenu={(e) => {
    // The webview's own menu (Back, Reload…) only where text is typed or selected.
    const el = e.target as HTMLElement;
    if (!el.closest("input, textarea, [contenteditable]") && !window.getSelection()?.toString()) e.preventDefault();
  }}
/>

<div class="window" class:narrow class:dark data-wallpaper={app.prefs.wallpaper}>
  {#if app.status === "starting"}
    <div class="boot" data-tauri-drag-region>
      <img src="/icon.png" alt="" width="84" height="84" />
      <div class="boot-row"><Spinner /> <span class="dim">{t("Starting the engine…")}</span></div>
    </div>
  {:else if app.status === "error"}
    <div class="boot" data-tauri-drag-region>
      <h2>{t("The engine couldn't start")}</h2>
      <p class="dim">{app.error}</p>
      <button class="btn primary" onclick={() => window.location.reload()}>{t("Retry")}</button>
    </div>
  {:else}
    {#if !narrow || (!app.selected && app.view === "chats")}
      <Sidebar {narrow} />
    {/if}
    <main class="content" class:hidden={narrow && app.view === "chats" && !app.selected}>
      <div class="topbar" data-tauri-drag-region>
        <!-- Over the chat's info panel, the panel's own buttons (its close cross) take the clicks. -->
        <div class="spacer" class:through={app.infoOpen && app.view === "chats" && !!app.selected} data-tauri-drag-region></div>
        <WindowControls />
      </div>
      {#key app.view}
        <!-- Another tab: its page comes in softly. -->
        <div class="view">
          {#if app.view === "chats"}
            {#if app.selected}
              {#key app.selected}
                <Conversation roomId={app.selected} {narrow} />
              {/key}
            {:else}
              <div class="empty" data-tauri-drag-region>
                <ChatCircleDots size={64} weight="thin" />
                <h2>{t("No conversation selected")}</h2>
                <p class="dim">{t("Pick a chat on the left, or start a new one.")}</p>
              </div>
            {/if}
          {:else if app.view === "accounts"}
            <Accounts />
          {:else if app.view === "settings"}
            <Settings />
          {:else if app.view === "stories"}
            <Stories />
          {/if}
        </div>
      {/key}
    </main>
  {/if}
  {#if narrow && app.view !== "chats"}
    <button class="narrow-back btn" onclick={() => (app.view = "chats")}>‹ {t("Chats")}</button>
  {/if}
  {#if updates.ready && !updates.later}
    <!-- Downloaded and checked; installed only when the user restarts for it. -->
    <div class="update glass" role="status">
      <span>{t("A new version is ready: restart to update")} <span class="dim">({updates.ready.version})</span></span>
      <button class="btn" onclick={() => (updates.later = true)}>{t("Later")}</button>
      <button class="btn primary" onclick={restartToUpdate}>{t("Restart")}</button>
    </div>
  {/if}
</div>

<Modals />
<ExtraModals />
<CallOverlay />
<ProModals />
{#if transcripts.choosing}
  <!-- The first voice message turned into text: a model to download first (it is then transcribed). -->
  <Modal onclose={() => (transcripts.choosing = null)} title={t("Voice message transcription")} width={480}>
    <TranscribeModels />
  </Modal>
{/if}
{#if app.snapPlayer}
  {@const p = app.snapPlayer}
  {#key p}
    <SnapPlayer
      roomId={p.roomId}
      name={p.name}
      avatar={p.avatar}
      snaps={p.snaps}
      onclose={() => (app.snapPlayer = null)}
      onchat={p.chat ? () => app.open(p.roomId) : undefined}
    />
  {/key}
{/if}
{#if app.status === "ready"}<Sheets />{/if}
<ContextMenu />
<Toasts />

<style>
  .window {
    position: relative;
    height: 100vh;
    display: flex;
    gap: 0;
    padding: 8px;
    /* The backdrop, also painted (fixed to the window) by the fades over it, so they match. */
    --backdrop: var(--window);
    background: var(--backdrop);
    overflow: hidden;
  }
  /* The conversation's backdrop (the floating sidebar sits over it, as in macOS 26). */
  .window[data-wallpaper="tahoe"] {
    --backdrop:
      radial-gradient(150% 120% at 125% -45%, color-mix(in srgb, #5ac8fa 18%, transparent), transparent 70%),
      radial-gradient(120% 110% at -25% 140%, color-mix(in srgb, #5856d6 18%, transparent), transparent 70%),
      var(--window);
  }
  .window[data-wallpaper="dusk"] {
    --backdrop:
      radial-gradient(150% 120% at 125% -45%, color-mix(in srgb, #ff9500 16%, transparent), transparent 70%),
      radial-gradient(120% 110% at -25% 140%, color-mix(in srgb, #ff2d55 16%, transparent), transparent 70%),
      var(--window);
  }
  .window[data-wallpaper="mint"] {
    --backdrop:
      radial-gradient(150% 120% at 125% -45%, color-mix(in srgb, #34c759 15%, transparent), transparent 70%),
      radial-gradient(120% 110% at -25% 140%, color-mix(in srgb, #30b0c7 18%, transparent), transparent 70%),
      var(--window);
  }
  /* Rounded corners, as the system's own windows (square again when maximized). */
  :global(html.framed:not(.maximized)) .window {
    border-radius: var(--r-window);
    box-shadow: inset 0 0 0 1px var(--separator);
  }
  .content {
    flex: 1;
    min-width: 0;
    position: relative;
    display: flex;
    flex-direction: column;
  }
  .view {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    animation: view-in 0.26s cubic-bezier(0.2, 0.8, 0.2, 1);
  }
  @keyframes view-in {
    from {
      opacity: 0;
      transform: translateY(6px);
    }
  }
  .topbar {
    position: absolute;
    top: 4px;
    right: 6px;
    left: 0;
    height: 34px;
    display: flex;
    align-items: center;
    z-index: 20;
    pointer-events: none;
  }
  .topbar .spacer {
    flex: 1;
    height: 100%;
    pointer-events: auto;
  }
  .topbar .spacer.through {
    pointer-events: none;
  }
  .topbar :global(.controls) {
    pointer-events: auto;
  }
  .empty {
    flex: 1;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 4px;
    color: var(--text-3);
    text-align: center;
    padding: 24px;
  }
  .empty h2 {
    color: var(--text-2);
    font-size: 17px;
    font-weight: 600;
    margin: 12px 0 0;
  }
  .empty p {
    margin: 0;
  }
  .boot {
    flex: 1;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 18px;
    text-align: center;
    padding: 24px;
  }
  .boot img {
    border-radius: 22%;
    box-shadow: var(--shadow);
  }
  .boot-row {
    display: flex;
    gap: 10px;
    align-items: center;
  }
  .update {
    position: absolute;
    left: 50%;
    bottom: 18px;
    transform: translateX(-50%);
    z-index: 40;
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 8px 10px 8px 16px;
    border-radius: 14px;
    font-size: 13px;
    box-shadow: var(--shadow);
    max-width: calc(100% - 32px);
  }
  .narrow-back {
    position: fixed;
    left: 14px;
    top: 12px;
    z-index: 30;
  }
</style>
