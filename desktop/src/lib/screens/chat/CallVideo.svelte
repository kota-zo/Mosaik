<script lang="ts">
  // A video call's pictures (CallVideo in VideoLink.kt): the peer's, full size, and ours in a
  // corner. Our camera is read here and each frame goes to the shell to be encoded (video.rs);
  // the peer's frames are decoded there and drawn here, the newest one at each screen refresh.
  import { invoke } from "@tauri-apps/api/core";
  import { onDestroy } from "svelte";
  import { t } from "../../i18n";

  let { id, camera, peerVideo }: { id: string; camera: boolean; peerVideo: boolean } = $props();

  const FPS = 15;
  const MAX_W = 640;

  let screen = $state<HTMLCanvasElement>();
  let self = $state<HTMLVideoElement>();
  let showing = $state(false);
  let aspect = $state(4 / 3);
  let cameraError = $state("");
  let stopped = false;

  // ---- The peer's picture ----

  const work = document.createElement("canvas");
  async function pull() {
    if (stopped) return;
    try {
      const buf = await invoke<ArrayBuffer>("call_video_frame", { id });
      if (buf && buf.byteLength > 12 && screen) {
        const v = new DataView(buf);
        const w = v.getUint32(0, true);
        const h = v.getUint32(4, true);
        const rot = ((v.getInt32(8, true) % 360) + 360) % 360;
        if (w && h && buf.byteLength >= 12 + w * h * 4) {
          if (work.width !== w || work.height !== h) {
            work.width = w;
            work.height = h;
          }
          work.getContext("2d")!.putImageData(new ImageData(new Uint8ClampedArray(buf, 12, w * h * 4), w, h), 0, 0);
          const side = rot % 180 !== 0;
          const cw = side ? h : w;
          const ch = side ? w : h;
          if (screen.width !== cw || screen.height !== ch) {
            screen.width = cw;
            screen.height = ch;
          }
          aspect = cw / ch;
          const g = screen.getContext("2d")!;
          g.save();
          g.translate(cw / 2, ch / 2);
          g.rotate((rot * Math.PI) / 180);
          g.drawImage(work, -w / 2, -h / 2);
          g.restore();
          showing = true;
        }
      }
    } catch {
      // The call ended or the shell is busy: the next refresh tries again.
    }
    if (!stopped) requestAnimationFrame(pull);
  }
  requestAnimationFrame(pull);

  // ---- Our camera ----

  let stream: MediaStream | null = null;
  let timer: ReturnType<typeof setInterval> | undefined;
  let sending = false;
  const grab = document.createElement("canvas");

  async function startCamera() {
    cameraError = "";
    try {
      stream = await navigator.mediaDevices.getUserMedia({ video: { width: { ideal: 640 }, height: { ideal: 480 }, frameRate: { ideal: FPS } }, audio: false });
    } catch (e) {
      cameraError = t("The camera can't be opened") + (e instanceof Error && e.message ? ` (${e.message})` : "");
      return;
    }
    if (stopped || !camera) return stopCamera();
    if (self) self.srcObject = stream;
    timer = setInterval(send, 1000 / FPS);
  }

  function stopCamera() {
    clearInterval(timer);
    timer = undefined;
    stream?.getTracks().forEach((tr) => tr.stop());
    stream = null;
    if (self) self.srcObject = null;
  }

  async function send() {
    if (sending || !self || self.readyState < 2) return;
    const vw = self.videoWidth;
    const vh = self.videoHeight;
    if (!vw || !vh) return;
    const scale = Math.min(1, MAX_W / vw);
    // H.264 wants even sides.
    const w = Math.max(2, Math.round((vw * scale) / 2) * 2);
    const h = Math.max(2, Math.round((vh * scale) / 2) * 2);
    if (grab.width !== w || grab.height !== h) {
      grab.width = w;
      grab.height = h;
    }
    const g = grab.getContext("2d", { willReadFrequently: true })!;
    g.drawImage(self, 0, 0, w, h);
    const px = g.getImageData(0, 0, w, h).data;
    sending = true;
    try {
      await invoke("call_video_send", new Uint8Array(px.buffer, px.byteOffset, px.byteLength), { headers: { "x-call": id, "x-width": String(w), "x-height": String(h) } });
    } catch {
      // A frame lost: the next one follows.
    }
    sending = false;
  }

  $effect(() => {
    if (camera && !stream) startCamera();
    else if (!camera && stream) stopCamera();
  });

  onDestroy(() => {
    stopped = true;
    stopCamera();
  });
</script>

<div class="stage">
  <canvas bind:this={screen} class:hidden={!showing || !peerVideo} style:aspect-ratio={aspect}></canvas>
  {#if !showing || !peerVideo}
    <span class="wait">{peerVideo ? t("Waiting for video…") : t("Their camera is off")}</span>
  {/if}
  <!-- svelte-ignore a11y_media_has_caption -->
  <video bind:this={self} class="self" class:hidden={!camera} autoplay muted playsinline></video>
  {#if cameraError}<span class="err">{cameraError}</span>{/if}
</div>

<style>
  .stage {
    position: absolute;
    inset: 0;
    background: #000;
    display: flex;
    align-items: center;
    justify-content: center;
    overflow: hidden;
  }
  canvas {
    max-width: 100%;
    max-height: 100%;
    width: auto;
    height: 100%;
    object-fit: contain;
  }
  .hidden {
    display: none;
  }
  .wait {
    color: #b0bec5;
    font-size: 14px;
  }
  .self {
    position: absolute;
    right: 14px;
    top: 14px;
    width: 22%;
    min-width: 120px;
    max-width: 220px;
    border-radius: 12px;
    transform: scaleX(-1);
    box-shadow: 0 4px 18px rgba(0, 0, 0, 0.5);
    background: #222;
  }
  .err {
    position: absolute;
    top: 14px;
    left: 14px;
    right: 250px;
    color: #ffb4a9;
    font-size: 12.5px;
  }
</style>
