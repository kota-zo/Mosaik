// Contact activity (Premium), as on Android (ActivityLog.kt): what the networks already tell this
// computer, kept as a timeline per chat for 30 days. Someone typing (or recording) and whether a
// message followed, or they stopped without sending; when they were online; when they read your
// messages. Nothing is asked of the networks for it, and it never leaves the computer.

import { isPermissionGranted, sendNotification } from "@tauri-apps/plugin-notification";
import * as m from "../engine/models";
import { inTauri, type Change } from "../engine/transport";
import { t } from "../i18n";

/** kind: typed, hesitated, recorded, recording_dropped, online, read. */
export interface ActivityEntry {
  user: string;
  kind: string;
  start: number;
  end: number;
}

const KEY = "mosaik.activity";
const ALERTS = "mosaik.activity.alerts";
const KEEP_MS = 30 * 24 * 3600_000;
const PER_ROOM = 400;
/** After typing stops, how long a message may take to arrive before it counts as hesitation. */
const SEND_GRACE_MS = 8_000;
const ME = "@me:omni.local";

interface Typing {
  start: number;
  type: string;
  before: string | null;
  known: boolean;
  timer?: ReturnType<typeof setTimeout>;
}

function read<T>(key: string, fallback: T): T {
  try {
    return JSON.parse(localStorage.getItem(key) ?? "") as T;
  } catch {
    return fallback;
  }
}

class ActivityState {
  /** Bumped when a chat's timeline changes, so screens read it again. */
  version = $state(0);
  /** Chats whose hesitations notify (`h`) or whose typing notifies (`t`). */
  alerts = $state<{ h: string[]; t: string[] }>(read(ALERTS, { h: [], t: [] }));

  private log: Record<string, ActivityEntry[]> = read(KEY, {});
  private typing = new Map<string, Typing>();
  private online = new Map<string, number>();
  private saveTimer: ReturnType<typeof setTimeout> | null = null;

  constructor() {
    // Older than 30 days: forgotten.
    const cut = Date.now() - KEEP_MS;
    for (const r of Object.keys(this.log)) {
      this.log[r] = this.log[r].filter((e) => e.start > cut);
      if (!this.log[r].length) delete this.log[r];
    }
  }

  of(room: string): ActivityEntry[] {
    void this.version;
    return (this.log[room] ?? []).slice().sort((a, b) => b.start - a.start);
  }

  clear(room: string) {
    delete this.log[room];
    this.persist();
  }

  setAlert(kind: "h" | "t", room: string, on: boolean) {
    const list = this.alerts[kind].filter((x) => x !== room);
    this.alerts = { ...this.alerts, [kind]: on ? [...list, room] : list };
    localStorage.setItem(ALERTS, JSON.stringify(this.alerts));
  }

  private add(room: string, e: ActivityEntry) {
    const list = (this.log[room] ??= []);
    list.push(e);
    if (list.length > PER_ROOM) list.splice(0, list.length - PER_ROOM);
    this.persist();
  }

  private persist() {
    this.version++;
    if (this.saveTimer) return;
    this.saveTimer = setTimeout(() => {
      this.saveTimer = null;
      try {
        localStorage.setItem(KEY, JSON.stringify(this.log));
      } catch {
        /* full */
      }
    }, 800);
  }

  /** Their newest message's id in the chat ("" when none). */
  private async lastFrom(room: string, user: string): Promise<string | null> {
    try {
      const list = await m.timeline(room, 0, 30);
      return [...list].reverse().find((x) => !x.mine && x.sender === user)?.id ?? "";
    } catch {
      return null;
    }
  }

  /** Every engine change goes through here; only kept with Premium (`recording`). */
  on(c: Change, recording: boolean, roomName: (id: string) => string) {
    if (!recording || !c.room_id) return;
    const room = c.room_id;
    const now = Date.now();
    switch (c.kind) {
      case "typing": {
        const user: string = c.data?.user_id ?? "";
        if (!user || user === ME) return;
        const key = room + "\u0000" + user;
        const timeout: number = c.data?.timeout_ms ?? 0;
        const cur = this.typing.get(key);
        if (timeout > 0) {
          let ty = cur;
          if (!ty) {
            const made: Typing = { start: now, type: c.data?.type ?? "", before: null, known: false };
            ty = made;
            this.typing.set(key, made);
            if (this.alerts.t.includes(room)) this.notify(t("%1 is typing…", roomName(room)), "");
            this.lastFrom(room, user).then((last) => {
              if (this.typing.get(key) === made && !made.known && last != null) {
                made.before = last;
                made.known = true;
              }
            });
          }
          // Ends by itself when the network stops renewing it.
          clearTimeout(ty.timer);
          ty.timer = setTimeout(() => this.stopTyping(room, user, Date.now() - 1000, roomName), timeout + 1000);
        } else if (cur) {
          clearTimeout(cur.timer);
          this.stopTyping(room, user, now, roomName);
        }
        break;
      }
      case "event": {
        // A new message from someone typing here: they sent, the session ends now.
        for (const [key, ty] of this.typing) {
          if (!key.startsWith(room + "\u0000")) continue;
          const user = key.slice(room.length + 1);
          this.lastFrom(room, user).then((last) => {
            if (ty.known && last != null && last !== ty.before) this.stopTyping(room, user, Date.now(), roomName, true);
          });
        }
        break;
      }
      case "presence": {
        const on = !!c.data?.online;
        const since = this.online.get(room);
        if (on && since == null) this.online.set(room, now);
        else if (!on && since != null) {
          this.online.delete(room);
          this.add(room, { user: "", kind: "online", start: since, end: now });
        }
        break;
      }
      case "receipt": {
        const user: string = c.data?.user_id ?? "";
        if (!user || user === ME) return;
        const ts: number = c.data?.ts > 0 ? c.data.ts : now;
        this.add(room, { user, kind: "read", start: ts, end: ts });
        break;
      }
    }
  }

  private async stopTyping(room: string, user: string, end: number, roomName: (id: string) => string, sentNow = false) {
    const key = room + "\u0000" + user;
    const ty = this.typing.get(key);
    if (!ty) return;
    this.typing.delete(key);
    clearTimeout(ty.timer);
    // Did a message from them follow? Give it a few seconds to arrive.
    let sent = sentNow;
    if (!sent) {
      await new Promise((r) => setTimeout(r, SEND_GRACE_MS));
      const last = await this.lastFrom(room, user);
      if (ty.known && last != null) sent = last !== ty.before;
      else sent = await m.timeline(room, 0, 10).then((l) => l.some((x) => !x.mine && x.sender === user && x.ts >= ty.start - 15_000)).catch(() => true);
    }
    const voice = ty.type === "recording_media";
    const kind = voice ? (sent ? "recorded" : "recording_dropped") : sent ? "typed" : "hesitated";
    this.add(room, { user, kind, start: ty.start, end });
    if (!sent && this.alerts.h.includes(room)) {
      const name = roomName(room);
      const secs = String(Math.max(1, Math.round((end - ty.start) / 1000)));
      this.notify(
        t("%1 hesitated", name),
        voice
          ? t("%1 started recording a voice note (%2 s), then stopped without sending it.", name, secs)
          : t("%1 started typing (%2 s), then stopped without sending anything.", name, secs),
      );
    }
  }

  private async notify(title: string, body: string) {
    if (!inTauri || !(await isPermissionGranted().catch(() => false))) return;
    sendNotification({ title, body });
  }
}

export const activity = new ActivityState();
