// The last messages of the chats likely to be opened next, read ahead into memory (as the
// Android app's Preloader): a chat opens with its messages already there, then refreshes.

import { mediaSrc } from "../engine/networks";
import { mediaUrlOf, msgType, timeline, type Message } from "../engine/models";

const KEEP = 40;
const PAGE = 60;

const cache = new Map<string, Message[]>();
const reading = new Map<string, Promise<void>>();

/** What is known of a chat, or nothing yet. */
export function cached(roomId: string): Message[] | undefined {
  return cache.get(roomId);
}

/** Keeps a chat's newest messages (the most recently used chats stay). */
export function remember(roomId: string, messages: Message[]) {
  cache.delete(roomId);
  cache.set(roomId, messages.slice(-PAGE));
  while (cache.size > KEEP) cache.delete(cache.keys().next().value!);
}

/** A chat changed: its copy is stale (it is read again when next wanted). */
export function forget(roomId: string) {
  cache.delete(roomId);
}

/** Reads a chat ahead (once at a time), and its last pictures into the webview's cache. */
export function prefetch(roomId: string, pictures = false): Promise<void> {
  if (cache.has(roomId)) return Promise.resolve();
  const busy = reading.get(roomId);
  if (busy) return busy;
  const p = timeline(roomId, 0, PAGE)
    .then((msgs) => {
      remember(roomId, msgs);
      if (pictures) {
        for (const m of msgs.slice(-6)) {
          if (msgType(m) !== "m.image" || m.content?.["com.omnichat.view_once"]) continue;
          const url = mediaUrlOf(m) || m.content?.info?.thumbnail_url;
          if (url) new Image().src = mediaSrc(url);
        }
      }
    })
    .catch(() => {})
    .finally(() => reading.delete(roomId));
  reading.set(roomId, p);
  return p;
}

/** At start: the chats most likely opened (unread, pinned, newest), one after another while idle. */
export function prefetchLikely(rooms: { id: string; unread?: number; pinned?: boolean; last_ts: number }[], count = 12) {
  const likely = rooms
    .slice()
    .sort((a, b) => Number(!!b.pinned) - Number(!!a.pinned) || Number((b.unread ?? 0) > 0) - Number((a.unread ?? 0) > 0) || b.last_ts - a.last_ts)
    .slice(0, count);
  const idle = (f: () => void) => ((window as any).requestIdleCallback ? (window as any).requestIdleCallback(f, { timeout: 2000 }) : setTimeout(f, 50));
  let i = 0;
  const next = () => {
    const r = likely[i++];
    if (!r) return;
    prefetch(r.id, i <= 4).finally(() => idle(next));
  };
  idle(next);
}
