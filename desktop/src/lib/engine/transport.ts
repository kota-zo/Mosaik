// How the UI reaches the engine: Tauri's invoke in the app, a small demo engine in a plain
// browser (`npm run dev` on its own, to work on screens without the engine).

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

export const inTauri = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

/** One change from the engine (inbox.rs `emit`). */
export interface Change {
  kind: string;
  room_id?: string;
  event_id?: string;
  network?: string;
  data?: any;
}

/** Calls an engine method by its Rust name, with its arguments by their Rust names. */
export async function call<T>(method: string, args: Record<string, unknown>): Promise<T> {
  if (!inTauri) {
    const { mockCall } = await import("./mock");
    return mockCall(method, args) as T;
  }
  return invoke<T>("engine_call", { method, args });
}

/** A command of the desktop shell itself (not the engine). */
export async function shell<T>(cmd: string, args: Record<string, unknown> = {}): Promise<T> {
  if (!inTauri) {
    const { mockShell } = await import("./mock");
    return mockShell(cmd, args) as T;
  }
  return invoke<T>(cmd, args);
}

const listeners = new Set<(c: Change) => void>();
let started = false;

function deliver(raw: string) {
  let c: Change;
  try {
    c = JSON.parse(raw);
  } catch {
    return;
  }
  for (const l of listeners) {
    try {
      l(c);
    } catch (e) {
      console.error("change listener", e);
    }
  }
}

/** Every change the engine sends, until the returned function is called. */
export function onChange(fn: (c: Change) => void): () => void {
  listeners.add(fn);
  if (!started) {
    started = true;
    if (inTauri) listen<string>("engine-change", (e) => deliver(e.payload));
    else import("./mock").then((m) => m.mockChanges(deliver));
  }
  return () => listeners.delete(fn);
}

/** Events of the shell (login pages). */
export function onShellEvent<T>(name: string, fn: (payload: T) => void): Promise<() => void> {
  if (!inTauri) return Promise.resolve(() => {});
  return listen<T>(name, (e) => fn(e.payload));
}

/** Parses an engine answer that is JSON in a string ("" and invalid JSON give `fallback`). */
export function parse<T>(s: string | null | undefined, fallback: T): T {
  if (!s) return fallback;
  try {
    return JSON.parse(s) as T;
  } catch {
    return fallback;
  }
}

/** Files the user picks in the system's dialog (run by the shell: the engine takes no other
 *  file from the page). `extensions` empty: any file. */
export async function pickFiles(opts: { multiple?: boolean; name?: string; extensions?: string[] } = {}): Promise<string[]> {
  if (!inTauri) return [];
  return shell<string[]>("pick_files", { multiple: !!opts.multiple, filterName: opts.name ?? null, extensions: opts.extensions ?? null });
}

/** One file picked (see pickFiles), or null. */
export async function pickFile(opts: { name?: string; extensions?: string[] } = {}): Promise<string | null> {
  return (await pickFiles({ ...opts, multiple: false }))[0] ?? null;
}

/** Bytes the page made (a pasted picture, a sticker, a story) as a file the engine can send:
 *  its path. Sent raw, not as a JSON list of numbers. */
export async function tempFile(name: string, data: Blob | ArrayBuffer | Uint8Array): Promise<string> {
  const bytes = data instanceof Blob ? new Uint8Array(await data.arrayBuffer()) : data instanceof Uint8Array ? data : new Uint8Array(data);
  if (!inTauri) return name;
  return invoke<string>("temp_file", bytes, { headers: { "x-name": encodeURIComponent(name) } });
}

/** Save as…: the shell asks where (its own dialog) and copies the file. Whether it was saved. */
export async function saveMedia(uri: string, name: string): Promise<boolean> {
  if (!inTauri) return false;
  return shell<boolean>("media_save", { uri, name });
}
