// The ring of an incoming call on the computer: two short tones repeated, made with Web Audio
// (no sound file to ship), until the call is answered, declined or ends. Before it, a call
// showed its overlay without a sound and was easy to miss with the window behind others.

let ctx: AudioContext | null = null;
let timer: ReturnType<typeof setInterval> | null = null;
let ringing = "";

function beep(at: number, freq: number, length: number) {
  if (!ctx) return;
  const osc = ctx.createOscillator();
  const gain = ctx.createGain();
  osc.type = "sine";
  osc.frequency.value = freq;
  gain.gain.setValueAtTime(0, at);
  gain.gain.linearRampToValueAtTime(0.18, at + 0.02);
  gain.gain.setValueAtTime(0.18, at + length - 0.05);
  gain.gain.linearRampToValueAtTime(0, at + length);
  osc.connect(gain).connect(ctx.destination);
  osc.start(at);
  osc.stop(at + length + 0.02);
}

function burst() {
  if (!ctx) return;
  const t = ctx.currentTime + 0.05;
  beep(t, 880, 0.35);
  beep(t + 0.45, 660, 0.35);
}

/** Rings for this call (once: a second call for the same ID changes nothing). */
export function startRing(id: string) {
  if (ringing === id) return;
  stopRing();
  ringing = id;
  try {
    ctx = new AudioContext();
    void ctx.resume().catch(() => {});
  } catch {
    ctx = null;
    return;
  }
  burst();
  timer = setInterval(burst, 2500);
}

export function stopRing() {
  ringing = "";
  if (timer) clearInterval(timer);
  timer = null;
  void ctx?.close().catch(() => {});
  ctx = null;
}
