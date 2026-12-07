// The phone's own tools, kept on this computer only (BeeperFeatures.kt's FolderStore and Pro.kt
// on Android): folders, quick replies, notes about a person, the away message and broadcasts.

import { api, timeline, type Room } from "../engine/models";

import { errText } from "../util/said";
import { t } from "../i18n";

function load<T>(key: string, fallback: T): T {
  try {
    const s = localStorage.getItem(key);
    return s ? (JSON.parse(s) ?? fallback) : fallback;
  } catch {
    return fallback;
  }
}
function save(key: string, value: unknown) {
  try {
    localStorage.setItem(key, JSON.stringify(value));
  } catch {
    // Storage full or off: the change lasts until the app closes.
  }
}

/** Fills a text meant for several people: {first} and {name} (also {prénom}, {prenom}, {nom}). */
export function personalise(text: string, name: string): string {
  const words = name
    .split(/[ _]/)
    .map((w) => w.replace(/^[^\p{L}\p{N}]+|[^\p{L}\p{N}]+$/gu, ""))
    .filter((w) => /\p{L}/u.test(w));
  const first = words[0] ?? name.trim();
  return text.replace(/\{(first|prénom|prenom)\}/giu, () => first).replace(/\{(name|nom)\}/giu, () => name.trim());
}

// ---- Folders ----

export interface FolderInfo {
  name: string;
  emoji: string;
  color: string;
  /** Shown in the filters over the chat list. */
  inBar: boolean;
  /** Its chats show only in the folder, not in "All". */
  apart: boolean;
  // What goes in by itself (empty: that condition doesn't count).
  networks: string[];
  kind: "" | "dm" | "group";
  words: string;
}

export const FOLDER_COLORS = ["#5E5CE6", "#007AFF", "#34C759", "#FF9500", "#FF2D55", "#AF52DE", "#30B0C7", "#8E8E93"];

const hasRule = (f: FolderInfo) => f.networks.length > 0 || !!f.kind || !!f.words.trim();

function takes(f: FolderInfo, r: Room): boolean {
  if (!hasRule(f) || r.request || r.server) return false;
  if (f.networks.length && !f.networks.includes(r.network)) return false;
  if ((f.kind === "dm" && !r.is_dm) || (f.kind === "group" && r.is_dm)) return false;
  const w = f.words
    .split(",")
    .map((x) => x.trim().toLowerCase())
    .filter(Boolean);
  return !w.length || w.some((x) => r.name.toLowerCase().includes(x));
}

// ---- Quick replies ----

export interface QuickReply {
  shortcut: string;
  text: string;
}

// ---- Notes about a person ----

export interface Card {
  note: string;
  status: "" | "lead" | "talks" | "client" | "done";
  company: string;
  email: string;
  phone: string;
}
export const EMPTY_CARD: Card = { note: "", status: "", company: "", email: "", phone: "" };
export const STATUSES: Card["status"][] = ["", "lead", "talks", "client", "done"];
export const statusName = (s: string) => ({ lead: t("Prospect"), talks: t("In discussion"), client: t("Client"), done: t("Closed") })[s] ?? t("No status");

// ---- Away message ----

export interface Away {
  on: boolean;
  text: string;
  /** Minutes of the day the user works, when the message isn't sent (equal: sent at any time). */
  from: number;
  to: number;
  /** Monday 1 … Sunday 7. */
  workDays: number[];
  networks: string[];
  /** Only the chats of this folder ("" for all). */
  folder: string;
}
const AWAY_DEFAULT: Away = { on: false, text: "", from: 9 * 60, to: 18 * 60, workDays: [1, 2, 3, 4, 5], networks: ["whatsapp"], folder: "" };
const AGAIN_MS = 12 * 3_600_000;

// ---- Broadcasts ----

export type TargetState = "waiting" | "sending" | "sent" | "failed";
export interface Target {
  roomId: string;
  name: string;
  network: string;
  state: TargetState;
  error: string;
  at: number;
}
export interface Broadcast {
  id: number;
  text: string;
  targets: Target[];
  stopped: boolean;
}
/** More at once would look like spam to the networks. */
export const BROADCAST_MAX = 100;

class Pro {
  folders = $state<FolderInfo[]>(load("mosaik.folders", []));
  /** By chat: the folders it was put in by hand, and "-name" for those it was taken out of. */
  private map = $state<Record<string, string[]>>(load("mosaik.folderMap", {}));
  replies = $state<QuickReply[]>(load("mosaik.quickReplies", []));
  cards = $state<Record<string, Card>>(load("mosaik.cards", {}));
  away = $state<Away>({ ...AWAY_DEFAULT, ...load<Partial<Away>>("mosaik.away", {}) });
  private awaySent: Record<string, number> = load("mosaik.awaySent", {});
  broadcasts = $state<Broadcast[]>(
    // A broadcast the app left in the middle: the chat it was sending to may have got it.
    load<Broadcast[]>("mosaik.broadcasts", []).map((b) => ({
      ...b,
      stopped: true,
      targets: b.targets.map((x) => (x.state === "sending" ? { ...x, state: "failed" as const, error: t("Interrupted: check in the chat whether it left.") } : x)),
    })),
  );
  running = $state<number | null>(null);
  private stopAsked = false;

  // ---- Folders ----

  private saveFolders() {
    save("mosaik.folders", this.folders);
    save("mosaik.folderMap", this.map);
  }

  folder(name: string): FolderInfo | undefined {
    return this.folders.find((f) => f.name === name);
  }

  /** False when another folder has that name. */
  saveFolder(was: string, f: FolderInfo): boolean {
    const name = f.name.trim();
    if (!name || this.folders.some((x) => x.name.toLowerCase() === name.toLowerCase() && x.name !== was)) return false;
    const next = { ...f, name };
    const at = this.folders.findIndex((x) => x.name === was);
    if (at >= 0) {
      this.folders = this.folders.map((x, i) => (i === at ? next : x));
      if (was !== name) {
        const m: Record<string, string[]> = {};
        for (const [id, list] of Object.entries(this.map)) m[id] = list.map((x) => (x === was ? name : x === "-" + was ? "-" + name : x));
        this.map = m;
      }
    } else this.folders = [...this.folders, next];
    this.saveFolders();
    return true;
  }

  deleteFolder(name: string) {
    this.folders = this.folders.filter((f) => f.name !== name);
    const m: Record<string, string[]> = {};
    for (const [id, list] of Object.entries(this.map)) {
      const rest = list.filter((x) => x !== name && x !== "-" + name);
      if (rest.length) m[id] = rest;
    }
    this.map = m;
    this.saveFolders();
  }

  moveFolder(name: string, by: number) {
    const list = [...this.folders];
    const at = list.findIndex((f) => f.name === name);
    const to = at + by;
    if (at < 0 || to < 0 || to >= list.length) return;
    list.splice(to, 0, list.splice(at, 1)[0]);
    this.folders = list;
    this.saveFolders();
  }

  /** The folder's chats among `rooms`: put there by hand or by its rule, less those taken out. */
  members(name: string, rooms: Room[]): Room[] {
    const f = this.folder(name);
    if (!f) return [];
    return rooms.filter((r) => {
      const own = this.map[r.id] ?? [];
      return own.includes(name) || (!own.includes("-" + name) && takes(f, r));
    });
  }

  inFolder(roomId: string, name: string, room?: Room): boolean {
    const own = this.map[roomId] ?? [];
    const f = this.folder(name);
    return own.includes(name) || (!!f && !!room && !own.includes("-" + name) && takes(f, room));
  }

  setInFolder(roomIds: string[], name: string, on: boolean) {
    const ruled = hasRule(this.folder(name) ?? ({ networks: [], kind: "", words: "" } as unknown as FolderInfo));
    const m = { ...this.map };
    for (const id of roomIds) {
      const set = new Set(m[id] ?? []);
      if (on) {
        set.add(name);
        set.delete("-" + name);
      } else {
        set.delete(name);
        // A chat the rule would put back is remembered as taken out.
        if (ruled) set.add("-" + name);
      }
      if (set.size) m[id] = [...set];
      else delete m[id];
    }
    this.map = m;
    this.saveFolders();
  }

  /** The chats kept out of "All". */
  apart(rooms: Room[]): Set<string> {
    const out = new Set<string>();
    for (const f of this.folders) if (f.apart) for (const r of this.members(f.name, rooms)) out.add(r.id);
    return out;
  }

  // ---- Quick replies ----

  /** Adds or replaces (`was`: the shortcut it had). False when the shortcut is another's. */
  saveReply(was: string, r: QuickReply): boolean {
    const shortcut = r.shortcut.trim().replace(/^\//, "");
    if (!shortcut || !r.text.trim()) return false;
    if (this.replies.some((x) => x.shortcut.toLowerCase() === shortcut.toLowerCase() && x.shortcut !== was)) return false;
    const next = { shortcut, text: r.text };
    const at = this.replies.findIndex((x) => x.shortcut === was);
    this.replies = at >= 0 ? this.replies.map((x, i) => (i === at ? next : x)) : [...this.replies, next];
    save("mosaik.quickReplies", this.replies);
    return true;
  }

  removeReply(shortcut: string) {
    this.replies = this.replies.filter((x) => x.shortcut !== shortcut);
    save("mosaik.quickReplies", this.replies);
  }

  /** The replies that go with what is being typed ("/bon" → "bonjour"), none when it isn't one. */
  matching(draft: string): QuickReply[] {
    if (!draft.startsWith("/") || draft.includes("\n")) return [];
    const q = draft.slice(1).trim().toLowerCase();
    return this.replies.filter((r) => r.shortcut.toLowerCase().startsWith(q) || (q.length >= 2 && r.text.toLowerCase().includes(q))).slice(0, 5);
  }

  // ---- Notes ----

  card(roomId: string): Card {
    return { ...EMPTY_CARD, ...(this.cards[roomId] ?? {}) };
  }

  setCard(roomId: string, c: Card) {
    const empty = Object.values(c).every((v) => !v);
    const next = { ...this.cards };
    if (empty) delete next[roomId];
    else next[roomId] = c;
    this.cards = next;
    save("mosaik.cards", next);
  }

  // ---- Away message ----

  setAway(a: Away) {
    this.away = a;
    save("mosaik.away", a);
  }

  /** Whether the user is away now (outside their working hours). */
  isAway(a: Away = this.away, now = new Date()): boolean {
    const day = ((now.getDay() + 6) % 7) + 1;
    const at = now.getHours() * 60 + now.getMinutes();
    if (a.from === a.to) return true;
    const inside = a.from < a.to ? at >= a.from && at < a.to : at >= a.from || at < a.to;
    return !a.workDays.includes(day) || !inside;
  }

  /** A new message: answers if it should (once per person and per half day). */
  async onMessage(room: Room | undefined, eventId: string, premium: boolean, reading: boolean, name: string) {
    const a = this.away;
    if (!a.on || !a.text.trim() || !premium || !room || reading || !this.isAway(a)) return;
    if (!room.is_dm || room.request || room.archived || room.server || !a.networks.includes(room.network)) return;
    if (a.folder && !this.inFolder(room.id, a.folder, room)) return;
    const now = Date.now();
    if (now - (this.awaySent[room.id] ?? 0) < AGAIN_MS) return;
    const recent = await timeline(room.id, 0, 20).catch(() => []);
    const fresh = recent.find((m) => m.id === eventId);
    // Old messages arriving late (after a reconnection) get no answer, nor what is no message.
    if (!fresh || fresh.mine || now - fresh.ts > 120_000 || !["m.text", "m.image", "m.video", "m.audio", "m.file"].includes(fresh.content?.msgtype ?? "")) return;
    // The user wrote there a moment ago: they are not away for this person.
    if (recent.some((m) => m.mine && now - m.ts < 15 * 60_000)) return;
    this.awaySent[room.id] = now;
    save("mosaik.awaySent", this.awaySent);
    await new Promise((r) => setTimeout(r, 2000));
    try {
      await api.sendText(room.id, personalise(a.text, name), "");
    } catch {
      delete this.awaySent[room.id];
      save("mosaik.awaySent", this.awaySent);
    }
  }

  // ---- Broadcasts ----

  private saveBroadcasts() {
    save("mosaik.broadcasts", this.broadcasts.slice(0, 40));
  }

  private target(id: number, roomId: string, f: (x: Target) => Target) {
    this.broadcasts = this.broadcasts.map((b) => (b.id === id ? { ...b, targets: b.targets.map((x) => (x.roomId === roomId ? f(x) : x)) } : b));
    this.saveBroadcasts();
  }

  /** Keeps the message and starts sending it. */
  startBroadcast(text: string, rooms: { id: string; name: string; network: string }[]): number {
    const id = Date.now();
    const seen = new Set<string>();
    const targets = rooms
      .filter((r) => !seen.has(r.id) && seen.add(r.id))
      .slice(0, BROADCAST_MAX)
      .map((r): Target => ({ roomId: r.id, name: r.name, network: r.network, state: "waiting", error: "", at: 0 }));
    this.broadcasts = [{ id, text, targets, stopped: false }, ...this.broadcasts];
    this.saveBroadcasts();
    this.resume(id);
    return id;
  }

  stopBroadcast(id: number) {
    if (this.running === id) this.stopAsked = true;
    this.broadcasts = this.broadcasts.map((b) => (b.id === id ? { ...b, stopped: true } : b));
    this.saveBroadcasts();
  }

  retryBroadcast(id: number) {
    this.broadcasts = this.broadcasts.map((b) => (b.id === id ? { ...b, targets: b.targets.map((x) => (x.state === "failed" ? { ...x, state: "waiting" as const, error: "" } : x)) } : b));
    this.resume(id);
  }

  removeBroadcast(id: number) {
    if (this.running === id) return;
    this.broadcasts = this.broadcasts.filter((b) => b.id !== id);
    this.saveBroadcasts();
  }

  /** Sends what is left, one after the other with a pause a person would take. */
  async resume(id: number) {
    if (this.running != null) return;
    this.running = id;
    this.stopAsked = false;
    this.broadcasts = this.broadcasts.map((b) => (b.id === id ? { ...b, stopped: false } : b));
    try {
      let first = true;
      for (;;) {
        const b = this.broadcasts.find((x) => x.id === id);
        const next = b?.targets.find((x) => x.state === "waiting");
        if (!b || !next || this.stopAsked) break;
        if (!first) {
          const [lo, hi] = b.targets.length > 20 ? [9_000, 18_000] : [4_000, 9_000];
          await new Promise((r) => setTimeout(r, lo + Math.random() * (hi - lo)));
          if (this.stopAsked) break;
        }
        first = false;
        this.target(id, next.roomId, (x) => ({ ...x, state: "sending", at: Date.now() }));
        try {
          await api.sendText(next.roomId, personalise(b.text, next.name), "");
          this.target(id, next.roomId, (x) => ({ ...x, state: "sent", at: Date.now() }));
        } catch (e) {
          this.target(id, next.roomId, (x) => ({ ...x, state: "failed", error: errText(e) }));
        }
      }
    } finally {
      this.running = null;
      this.saveBroadcasts();
    }
  }

  /** Who answered since: the last message of their chat is theirs, and newer. */
  answered(b: Broadcast, rooms: Room[]): Set<string> {
    const byId = new Map(rooms.map((r) => [r.id, r]));
    return new Set(b.targets.filter((x) => x.state === "sent" && byId.get(x.roomId) && !byId.get(x.roomId)!.preview_mine && byId.get(x.roomId)!.last_ts > x.at).map((x) => x.roomId));
  }
}

export const pro = new Pro();
