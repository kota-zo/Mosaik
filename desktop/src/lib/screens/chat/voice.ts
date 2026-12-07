// Voice messages: the shell records and encodes them (voice.rs), the engine sends them.

import { shell } from "../../engine/transport";

export interface VoiceRecording {
  started: number;
  stop: () => Promise<{ path: string; durationMs: number; waveform: number[] }>;
}

export async function startVoice(): Promise<VoiceRecording> {
  await shell("voice_start");
  let done = false;
  return {
    started: Date.now(),
    async stop() {
      if (done) return { path: "", durationMs: 0, waveform: [] };
      done = true;
      const r = await shell<{ path: string; duration_ms: number; waveform: number[] } | null>("voice_stop", { keep: true });
      return { path: r?.path ?? "", durationMs: r?.duration_ms ?? 0, waveform: r?.waveform ?? [] };
    },
  };
}

export const cancelVoice = () => shell("voice_stop", { keep: false });
