<script lang="ts">
  // A call, over the window: ringing, connecting, connected. Sound runs in the shell
  // (calls.rs) as soon as the call connects.
  import { api } from "../engine/models";
  import { networkName } from "../engine/networks";
  import { t } from "../i18n";
  import { app } from "../state/app.svelte";
  import Avatar from "../ui/Avatar.svelte";
  import Phone from "phosphor-svelte/lib/Phone";
  import PhoneDisconnect from "phosphor-svelte/lib/PhoneDisconnect";
  import Microphone from "phosphor-svelte/lib/Microphone";
  import MicrophoneSlash from "phosphor-svelte/lib/MicrophoneSlash";
  import VideoCamera from "phosphor-svelte/lib/VideoCamera";
  import VideoCameraSlash from "phosphor-svelte/lib/VideoCameraSlash";
  import CallVideo from "./chat/CallVideo.svelte";

  /** Networks whose calls carry video here (as on the phone). */
  const VIDEO_NETWORKS = ["whatsapp"];

  let c = $derived(app.call);
  let videoNet = $derived(!!c && VIDEO_NETWORKS.includes(c.network));
  let showVideo = $derived(!!c && videoNet && c.state === "connected" && (c.video || !!c.camera || !!c.peerVideo));
  let cameraBusy = $state(false);
  // A request waved away stays hidden; the peer's next one shows again.
  let requestHidden = $state(false);
  $effect(() => {
    if (!c?.videoRequest) requestHidden = false;
  });

  async function setCamera(on: boolean) {
    if (!c || cameraBusy) return;
    cameraBusy = true;
    const id = c.id;
    await app.run(() => api.setCallCamera(id, on));
    if (app.call?.id === id) app.call = { ...app.call, camera: on, video: app.call.video || on };
    cameraBusy = false;
  }
  let since = $state(0);
  let now = $state(Date.now());

  $effect(() => {
    if (c?.state === "connected" && !since) since = Date.now();
    if (!c || c.state === "ended") since = 0;
  });
  $effect(() => {
    const i = setInterval(() => (now = Date.now()), 1000);
    return () => clearInterval(i);
  });

  let status = $derived.by(() => {
    if (!c) return "";
    switch (c.state) {
      case "ringing":
        return c.outgoing ? t("Ringing…") : c.video ? t("Incoming video call") : t("Incoming voice call");
      case "connecting":
        return t("Connecting…");
      case "connected": {
        const s = Math.floor((now - (since || now)) / 1000);
        return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
      }
      case "ended":
        return t("Call ended") + (c.reason ? " · " + c.reason : "");
      default:
        return c.state;
    }
  });

  function hangup() {
    if (!c) return;
    const id = c.id;
    if (c.state === "ringing" && !c.outgoing) app.run(() => api.declineCall(id));
    else app.run(() => api.declineCall(id));
    app.call = { ...c, state: "ended" };
  }

  function toggleMute() {
    if (!c) return;
    const muted = !c.muted;
    app.call = { ...c, muted };
    app.run(() => api.setCallMuted(c!.id, muted));
  }
</script>

{#snippet buttons(cc: NonNullable<typeof c>)}
  {#if cc.state === "ringing" && !cc.outgoing}
    <button class="round red" aria-label={t("Decline")} onclick={hangup}><PhoneDisconnect size={22} weight="fill" /></button>
    <button class="round green" aria-label={t("Answer")} onclick={() => app.run(() => api.answerCall(cc.id))}>
      {#if cc.video}<VideoCamera size={22} weight="fill" />{:else}<Phone size={22} weight="fill" />{/if}
    </button>
  {:else if cc.state !== "ended"}
    <button class="round grey" aria-label={t("Microphone")} title={t("Microphone")} onclick={toggleMute}>
      {#if cc.muted}<MicrophoneSlash size={20} />{:else}<Microphone size={20} />{/if}
    </button>
    {#if videoNet && cc.state === "connected"}
      <button class="round grey" class:on={cc.camera} aria-label={t("Camera")} title={t("Camera")} disabled={cameraBusy} onclick={() => setCamera(!cc.camera)}>
        {#if cc.camera}<VideoCamera size={20} weight="fill" />{:else}<VideoCameraSlash size={20} />{/if}
      </button>
    {/if}
    <button class="round red" aria-label={t("Hang up")} onclick={hangup}><PhoneDisconnect size={22} weight="fill" /></button>
  {/if}
{/snippet}

{#if c}
  {@const notes = [
    c.emojis && c.state !== "ringing" ? t("Encryption key: %1", c.emojis) : "",
    c.video && c.state !== "ringing" && !videoNet ? t("Video isn't supported on this network yet: audio only.") : "",
    !c.audio && c.state !== "ended" ? t("Sound for Telegram calls isn't supported yet: the call connects, but no audio is sent or played.") : "",
  ].filter(Boolean)}
  {#if showVideo}
    <div class="vcall">
      <CallVideo id={c.id} camera={!!c.camera} peerVideo={!!c.peerVideo} />
      <div class="vbar">
        <div class="txt">
          <b class="ellipsis">{c.name || networkName(c.network)}</b>
          <span>{status}</span>
        </div>
        <div class="btns">{@render buttons(c)}</div>
      </div>
    </div>
  {:else}
    <div class="call glass" class:ended={c.state === "ended"}>
      <Avatar name={c.name} size={56} network={c.network} />
      <div class="txt">
        <b class="ellipsis">{c.name || networkName(c.network)}</b>
        <span class="dim">{status}</span>
        {#each notes as n}<span class="note">{n}</span>{/each}
      </div>
      <div class="btns">{@render buttons(c)}</div>
    </div>
  {/if}
  {#if c.videoRequest && !requestHidden && !c.camera && c.state === "connected"}
    <div class="request glass">
      <span>{t("%1 wants to switch to video", c.name || networkName(c.network))}</span>
      <button class="btn" onclick={() => (requestHidden = true)}>{t("Not now")}</button>
      <button
        class="btn primary"
        onclick={() => {
          requestHidden = true;
          setCamera(true);
        }}>{t("Switch to video")}</button
      >
    </div>
  {/if}
{/if}

<style>
  .call {
    position: fixed;
    top: 14px;
    left: 50%;
    transform: translateX(-50%);
    z-index: 70;
    display: flex;
    align-items: center;
    gap: 14px;
    padding: 12px 14px 12px 14px;
    border-radius: 24px;
    background: var(--glass-strong);
    box-shadow: var(--shadow);
    min-width: 380px;
    max-width: calc(100vw - 32px);
    animation: pop-in 0.25s cubic-bezier(0.2, 0.9, 0.3, 1.2);
  }
  .call.ended {
    opacity: 0.85;
  }
  .txt {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 1px;
  }
  .txt b {
    font-size: 15px;
  }
  .note {
    font-size: 11.5px;
    color: var(--text-2);
  }
  .vcall {
    position: fixed;
    z-index: 70;
    left: 50%;
    top: 50%;
    transform: translate(-50%, -50%);
    width: min(960px, calc(100vw - 48px));
    height: min(680px, calc(100vh - 48px));
    border-radius: 22px;
    overflow: hidden;
    background: #000;
    box-shadow: var(--shadow);
    animation: pop-in 0.25s ease-out;
  }
  .vbar {
    position: absolute;
    left: 0;
    right: 0;
    bottom: 0;
    display: flex;
    align-items: center;
    gap: 14px;
    padding: 30px 20px 18px;
    color: #fff;
    background: linear-gradient(transparent, rgba(0, 0, 0, 0.65));
  }
  .vbar .grey {
    background: rgba(255, 255, 255, 0.2);
    color: #fff;
  }
  .grey.on {
    background: #fff;
    color: #000;
  }
  .vbar .grey.on {
    background: #fff;
    color: #000;
  }
  .request {
    position: fixed;
    z-index: 71;
    top: 14px;
    left: 50%;
    transform: translateX(-50%);
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 10px 12px 10px 16px;
    border-radius: 16px;
    background: var(--card);
    box-shadow: var(--shadow);
    font-size: 13.5px;
  }
  .btns {
    display: flex;
    gap: 10px;
  }
  .round:disabled {
    opacity: 0.5;
  }
  .round {
    width: 46px;
    height: 46px;
    border-radius: 50%;
    display: flex;
    align-items: center;
    justify-content: center;
    color: #fff;
  }
  .red {
    background: var(--red);
  }
  .green {
    background: var(--green);
  }
  .grey {
    background: var(--fill-strong);
    color: var(--text);
  }
</style>
