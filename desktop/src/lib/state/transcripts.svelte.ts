// Voice messages to text (Transcriber.kt on Android): the engine runs whisper.cpp on the
// computer; the shell keeps the models (whisper.rs); here the voice message is decoded to what
// the model reads (16 kHz, one channel, floats) and the text is kept for the chat.

import { invoke } from "@tauri-apps/api/core";

import { errText } from "../util/said";
import { listen } from "@tauri-apps/api/event";
import { api, mediaUrlOf, type Message } from "../engine/models";
import { mediaSrc } from "../engine/networks";
import { inTauri, onChange, parse } from "../engine/transport";
import { t } from "../i18n";
import { app } from "./app.svelte";

export interface ModelInfo {
  id: "TINY" | "BASE" | "SMALL" | "TURBO";
  size: number;
  here: boolean;
}

/** What each model is, in words (as on the phone). */
export const MODEL_TEXT: Record<string, [string, string]> = {
  TINY: ["Very light", "The fastest, makes mistakes."],
  BASE: ["Light model", "Quick, fine for clear voices."],
  SMALL: ["Balanced", "Accurate, a few seconds per message."],
  TURBO: ["Maximum", "The most accurate, slower and heavier."],
};

class Transcripts {
  models = $state<ModelInfo[]>([]);
  recommended = $state("");
  chosen = $state<string | null>(null);
  path = $state<string | null>(null);
  supported = $state<boolean | null>(null);
  /** The model being downloaded, and how far (0..1). */
  downloading = $state<{ id: string; progress: number } | null>(null);
  downloadError = $state("");
  /** How far each transcription is (0..100), by message. */
  progress = $state<Record<string, number>>({});
  texts = $state<Record<string, string>>({});
  failed = $state<Record<string, string>>({});
  /** The models sheet, open for a message that waits for a model. */
  choosing = $state<{ roomId: string; msg: Message } | null>(null);
  private started = false;
  private queue: Promise<unknown> = Promise.resolve();

  private start() {
    if (this.started || !inTauri) return;
    this.started = true;
    listen<any>("whisper-download", (e) => {
      const d = e.payload ?? {};
      if (d.progress != null) this.downloading = { id: d.id, progress: d.progress };
      if (d.error) {
        this.downloading = null;
        this.downloadError = d.error === "canceled" ? "" : d.error === "damaged" ? t("The file arrived damaged.") : t("The model could not be downloaded.") + " " + d.error;
        this.refresh();
      }
      if (d.done) {
        this.downloading = null;
        this.refresh().then(() => {
          const w = this.choosing;
          if (w) {
            this.choosing = null;
            this.transcribe(w.roomId, w.msg);
          }
        });
      }
    });
    onChange((c) => {
      if (c.kind === "transcript" && c.event_id && c.event_id in this.progress) {
        this.progress = { ...this.progress, [c.event_id]: Number(c.data?.progress) || 0 };
      }
    });
  }

  async refresh() {
    this.start();
    if (!inTauri) return;
    const r = await invoke<any>("whisper_models").catch(() => null);
    if (r) {
      this.models = r.models;
      this.recommended = r.recommended;
      this.chosen = r.chosen ?? null;
      this.path = r.path ?? null;
      if (r.downloading && !this.downloading) this.downloading = { id: "", progress: 0 };
    }
    if (this.supported == null) this.supported = await api.transcribeSupported().catch(() => false);
  }

  async download(id: string) {
    this.downloadError = "";
    this.downloading = { id, progress: 0 };
    await invoke("whisper_download", { id }).catch((e) => {
      this.downloading = null;
      this.downloadError = errText(e);
    });
  }

  cancel() {
    invoke("whisper_cancel").catch(() => {});
  }

  async remove(id: string) {
    await invoke("whisper_remove", { id }).catch(() => {});
    api.transcribeRelease().catch(() => {});
    await this.refresh();
  }

  async choose(id: string) {
    await invoke("whisper_choose", { id }).catch(() => {});
    await this.refresh();
  }

  /** A transcript made before (here, or kept by the engine for the search). */
  async known(eventId: string): Promise<string> {
    if (this.texts[eventId]) return this.texts[eventId];
    const s = await api.transcript(eventId).catch(() => "");
    if (s) this.texts = { ...this.texts, [eventId]: s };
    return s;
  }

  forget() {
    this.texts = {};
    api.forgetTranscripts().catch(() => {});
  }

  /** Asks for a voice message's text: Premium first, then a model if none is here yet. */
  async request(roomId: string, msg: Message) {
    if (!app.premium.premium) {
      app.view = "settings";
      app.settingsSection = "premium";
      return;
    }
    await this.refresh();
    if (!this.chosen) this.choosing = { roomId, msg };
    else this.transcribe(roomId, msg);
  }

  /** One at a time: a transcription uses the processor fully. */
  transcribe(roomId: string, msg: Message) {
    const id = msg.id;
    if (id in this.progress) return;
    this.progress = { ...this.progress, [id]: 0 };
    const { [id]: _, ...rest } = this.failed;
    this.failed = rest;
    this.queue = this.queue.then(() => this.run(roomId, msg)).catch(() => {});
  }

  private async run(roomId: string, msg: Message) {
    const id = msg.id;
    let pcmPath = "";
    try {
      if (!this.path) throw new Error(t("Choose a model first"));
      const pcm = await toPcm(mediaSrc(mediaUrlOf(msg)));
      pcmPath = await invoke<string>("whisper_pcm", new Uint8Array(pcm.buffer, pcm.byteOffset, pcm.byteLength));
      const o = parse<any>(await api.transcribe(roomId, id, this.path, pcmPath, app.prefs.transcribeLanguage), {});
      const text = String(o.text ?? "").trim();
      this.texts = { ...this.texts, [id]: text };
      if (!text) this.failed = { ...this.failed, [id]: t("No words heard.") };
    } catch (e) {
      const s = e instanceof Error ? e.message : String(e);
      invoke("ui_log", { level: "warn", message: `transcription of ${id}: ${s} ${(e as any)?.cause ?? ""}` }).catch(() => {});
      this.failed = { ...this.failed, [id]: /premium/i.test(s) ? t("Transcription is a Premium feature") : errText(e) || t("Can't play this audio") };
    } finally {
      if (pcmPath) invoke("whisper_pcm_done", { path: pcmPath }).catch(() => {});
      const { [id]: _, ...rest } = this.progress;
      this.progress = rest;
    }
  }
}

export const transcripts = new Transcripts();

/** Decodes a voice message to 16 kHz mono floats; a second and a tenth at least, as the model wants. */
async function toPcm(src: string): Promise<Float32Array> {
  const res = await fetch(src);
  if (!res.ok) throw new Error(t("Can't play this audio"), { cause: `HTTP ${res.status} for ${src}` });
  const bytes = await res.arrayBuffer();
  // An offline context at 16 kHz decodes and resamples in one go.
  const ctx = new OfflineAudioContext(1, 16_000, 16_000);
  let buf: AudioBuffer;
  try {
    buf = await ctx.decodeAudioData(bytes);
  } catch (e) {
    throw new Error(t("Can't play this audio"), { cause: `decoding ${bytes.byteLength} bytes: ${e}` });
  }
  const n = Math.max(buf.length, 17_600);
  const out = new Float32Array(n);
  for (let c = 0; c < buf.numberOfChannels; c++) {
    const ch = buf.getChannelData(c);
    for (let i = 0; i < ch.length; i++) out[i] += ch[i] / buf.numberOfChannels;
  }
  return out;
}
