// Focus modes made by the user ("Work", "Home"…), as on Android (Focus.kt): while one is on,
// notifications stay quiet (no pop-up, no sound), except from the chats allowed to break through
// in that mode; calls ring only from them, and only if the mode lets their calls through.
//
// A mode is turned on by hand (until turned off) or by its schedule. Turning off a mode its
// schedule turned on keeps it off until that period ends. Kept on this computer only.

import type { Room } from "../engine/models";

export interface FocusMode {
  id: string;
  name: string;
  emoji: string;
  /** Chats allowed to notify. */
  allowed: string[];
  /** Calls from the allowed chats ring. */
  calls: boolean;
  /** Groups notify as usual. */
  groups: boolean;
  schedule: boolean;
  /** 1 Monday … 7 Sunday. */
  days: number[];
  /** Minutes of the day. */
  from: number;
  to: number;
}

export const FOCUS_EMOJIS = ["🎯", "💼", "🏠", "🌙", "📚", "🏋️", "🚗", "🎮", "🧘", "❤️", "✈️", "🍽️"];

const KEY = "mosaik.focus";

interface Stored {
  modes: FocusMode[];
  on: string | null;
  last: string | null;
  skip: string;
}

function load(): Stored {
  try {
    const o = JSON.parse(localStorage.getItem(KEY) ?? "{}");
    return { modes: o.modes ?? [], on: o.on ?? null, last: o.last ?? null, skip: o.skip ?? "" };
  } catch {
    return { modes: [], on: null, last: null, skip: "" };
  }
}

/** When the schedule period `now` is in ends (ms), or null when not in one. A period may run
 *  past midnight (22:00 → 07:00): it belongs to the day it started. */
export function periodEnd(m: FocusMode, now = Date.now()): number | null {
  if (!m.schedule || m.days.length === 0) return null;
  const d = new Date(now);
  const minute = d.getHours() * 60 + d.getMinutes();
  const dayOf = (x: Date) => ((x.getDay() + 6) % 7) + 1; // Monday 1 … Sunday 7
  const at = (shift: number, min: number) => {
    const c = new Date(now);
    c.setDate(c.getDate() + shift);
    c.setHours(Math.floor(min / 60), min % 60, 0, 0);
    return c.getTime();
  };
  const today = dayOf(d);
  const yesterday = ((today + 5) % 7) + 1;
  if (m.from === m.to) return m.days.includes(today) ? at(1, 0) : null; // all day
  if (m.from < m.to) return m.days.includes(today) && minute >= m.from && minute < m.to ? at(0, m.to) : null;
  if (m.days.includes(today) && minute >= m.from) return at(1, m.to);
  if (m.days.includes(yesterday) && minute < m.to) return at(0, m.to);
  return null;
}

class FocusState {
  private s = $state<Stored>(load());
  /** Ticks every minute so schedules turn modes on and off by themselves. */
  private now = $state(Date.now());

  constructor() {
    if (typeof window !== "undefined") setInterval(() => (this.now = Date.now()), 30_000);
  }

  /** The mode turned on by hand (it stays on until turned off), if any. */
  get onByHand(): string | null {
    return this.s.on;
  }

  get modes(): FocusMode[] {
    return this.s.modes;
  }

  /** The mode on now (by hand, else by its schedule), or null. */
  active = $derived.by((): FocusMode | null => {
    const now = this.now;
    const list = this.s.modes;
    if (this.s.on) {
      const m = list.find((x) => x.id === this.s.on);
      if (m) return m;
    }
    return list.find((m) => m.schedule && ((e) => e != null && this.s.skip !== `${m.id}@${e}`)(periodEnd(m, now))) ?? null;
  });

  private save() {
    try {
      localStorage.setItem(KEY, JSON.stringify(this.s));
    } catch {
      /* private window */
    }
  }

  newId() {
    return "f" + Date.now().toString(36);
  }

  /** Adds or replaces a mode (by its id). */
  put(m: FocusMode) {
    const i = this.s.modes.findIndex((x) => x.id === m.id);
    this.s.modes = i >= 0 ? this.s.modes.map((x) => (x.id === m.id ? m : x)) : [...this.s.modes, m];
    this.save();
  }

  remove(id: string) {
    if (this.s.on === id) this.s.on = null;
    if (this.s.last === id) this.s.last = null;
    this.s.modes = this.s.modes.filter((x) => x.id !== id);
    this.save();
  }

  /** Turns a mode on by hand (another one goes off), or off. */
  set(id: string, on: boolean) {
    const m = this.s.modes.find((x) => x.id === id);
    if (!m) return;
    this.s.last = id;
    if (on) {
      this.s.on = id;
      this.s.skip = "";
    } else {
      if (this.s.on === id) this.s.on = null;
      // On by its schedule: off until this period ends.
      const e = periodEnd(m);
      if (e != null) this.s.skip = `${m.id}@${e}`;
    }
    this.now = Date.now();
    this.save();
  }

  /** The mode on goes off; none on, the last one used comes on. */
  toggle() {
    const a = this.active;
    if (a) this.set(a.id, false);
    else {
      const m = this.s.modes.find((x) => x.id === this.s.last) ?? this.s.modes[0];
      if (m) this.set(m.id, true);
    }
  }

  /** Whether a chat's notification comes as usual (true), or quietly because of the mode on. */
  lets(room: Room): boolean {
    const m = this.active;
    if (!m) return true;
    if (!room.is_dm && m.groups) return true;
    return m.allowed.includes(room.id);
  }

  /** Whether a call rings in the mode on. The call says only its network and name: it is the
   *  chat with that name. */
  letsCall(network: string, name: string, rooms: Room[]): boolean {
    const m = this.active;
    if (!m) return true;
    if (!m.calls) return false;
    const n = name.trim().toLowerCase();
    if (!n) return false;
    return rooms.some((r) => r.network === network && r.is_dm && r.name.trim().toLowerCase() === n && m.allowed.includes(r.id));
  }
}

export const focus = new FocusState();
