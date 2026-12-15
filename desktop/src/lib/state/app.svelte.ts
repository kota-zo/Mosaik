// The app's state: accounts, the chat list, what is open, and the user's preferences. Screens
// read it; the engine's changes keep it current.

import { forget as forgetTimeline, prefetchLikely } from "./timelines";
import * as m from "../engine/models";
import { api } from "../engine/models";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { inTauri, onChange, onShellEvent, parse, shell, type Change } from "../engine/transport";
import { pro } from "./pro.svelte";
import { networkName } from "../engine/networks";
import { lang, t } from "../i18n";
import { errText } from "../util/said";
import { notifyCall, notifyMessage, notifyReminder } from "./notify";
import { startRing, stopRing } from "./ringtone";
import { toast } from "./toast.svelte";
import { focus } from "./focus.svelte";
import { referral } from "./referral.svelte";
import { activity } from "./activity.svelte";

export type View = "chats" | "stories" | "accounts" | "settings";

export interface Prefs {
  theme: "auto" | "light" | "dark";
  wallpaper: "none" | "tahoe" | "dusk" | "mint";
  snapsInAll: boolean;
  previews: boolean;
  sound: boolean;
  enterSends: boolean;
  /** Network filters hidden from the sidebar. */
  hiddenNetworks: string[];
  /** The language voice messages are transcribed in ("" to find it). */
  transcribeLanguage: string;
  /** Labs: networks less tested than the others (LinkedIn…) can be added. */
  experimentalNetworks: boolean;
  /** Mosaik's own look in every chat (off: each network's chats look like its app). */
  mosaikEverywhere: boolean;
  /** Look for updates at start and daily (they install only when the user restarts for them). */
  autoUpdate: boolean;
}

const DEFAULT_PREFS: Prefs = {
  theme: "auto",
  wallpaper: "tahoe",
  snapsInAll: false,
  previews: true,
  sound: true,
  enterSends: true,
  hiddenNetworks: [],
  transcribeLanguage: "",
  experimentalNetworks: false,
  mosaikEverywhere: true,
  autoUpdate: true,
};

function loadPrefs(): Prefs {
  try {
    return { ...DEFAULT_PREFS, ...JSON.parse(localStorage.getItem("mosaik.prefs") ?? "{}") };
  } catch {
    return { ...DEFAULT_PREFS };
  }
}

export interface CallInfo {
  id: string;
  network: string;
  state: string;
  name: string;
  video: boolean;
  outgoing: boolean;
  reason: string;
  emojis: string;
  audio: boolean;
  muted?: boolean;
  /** Our picture is sent; the peer's comes; the peer asks to switch to video. */
  camera?: boolean;
  peerVideo?: boolean;
  videoRequest?: boolean;
}

class AppState {
  status = $state<"starting" | "ready" | "error">("starting");
  error = $state("");
  networks = $state<m.NetworkInfo[]>([]);
  rooms = $state<m.Room[]>([]);
  archived = $state<m.Room[]>([]);
  view = $state<View>("chats");
  /** "all", "unread", "requests", "archived" or a network id. */
  filter = $state("all");
  query = $state("");
  selected = $state<string | null>(null);
  infoOpen = $state(false);
  /** The interface is dark (the setting, or the system's when it follows it). */
  dark = $state(true);
  /** Reminders waiting (`reminders`): checked every half minute, shown when due. */
  reminders = $state<{ id: number; room: string; name: string; text: string; at: number }[]>([]);

  /** Snaps playing (Snapchat's full-screen player), from a bubble, a chat's banner or the list. */
  snapPlayer = $state<{ roomId: string; name: string; avatar: string; snaps: m.Message[]; chat: boolean } | null>(null);
  /** Who types where: room → user ids (until their timeout). */
  typing = $state<Record<string, string[]>>({});
  call = $state<CallInfo | null>(null);
  /** A Settings section to open (Premium, from a feature that needs it). */
  settingsSection = $state<string | null>(null);
  premium = $state<m.Premium>({ premium: false });
  prefs = $state<Prefs>(loadPrefs());
  /** A modal screen over everything (new chat, forward…), by name, with its argument. */
  modal = $state<{ name: string; arg?: any } | null>(null);
  /** The message to scroll to when a chat opens (search results). */
  focusEvent = $state<string | null>(null);
  windowFocused = $state(true);
  /** Each network's default account (network → login ID), where it has several. */
  defaults = $state<Record<string, string>>({});

  private roomTimer: ReturnType<typeof setTimeout> | null = null;
  private pendingRooms = new Set<string>();
  private typingTimers = new Map<string, ReturnType<typeof setTimeout>>();

  /** Networks with an account. */
  connected = $derived(this.networks.filter((n) => n.logins.length > 0));

  selectedRoom = $derived(this.rooms.find((r) => r.id === this.selected) ?? this.archived.find((r) => r.id === this.selected) ?? null);

  unreadTotal = $derived(this.rooms.filter((r) => !r.muted && m.inAll(r) && m.unreadInAll(r, this.prefs.snapsInAll)).length);

  savePrefs() {
    try {
      localStorage.setItem("mosaik.prefs", JSON.stringify(this.prefs));
    } catch {
      /* private window */
    }
  }

  async init() {
    const err = await shell<string>("engine_status").catch((e) => String(e));
    if (err) {
      this.status = "error";
      this.error = errText(err);
      return;
    }
    onChange((c) => this.onChange(c));
    // Premium may wait on the licence server: not before the first screen.
    this.loadPremium();
    try {
      await this.loadNetworks(true);
      await this.readRooms();
    } catch (e) {
      this.error = errText(e);
      this.status = "error";
      return;
    }
    this.status = "ready";
    // The chats likely opened first are read ahead (state/timelines).
    prefetchLikely(this.rooms);
    this.loadReminders().then(() => this.remindDue());
    setInterval(() => this.remindDue(), 30_000);
    if (this.connected.length === 0) this.view = "accounts";
    // The app's language (with the system's region when they agree) for the texts the engine
    // and the networks write themselves ("You", "Someone", group names…).
    const sys = navigator.language || "en";
    // Then the system's other languages, which the web clients' Accept-Language lists too.
    const first = sys.slice(0, 2).toLowerCase() === lang ? sys : lang;
    const all = [first, ...(navigator.languages ?? [])].filter((t, i, a) => t && a.indexOf(t) === i).slice(0, 6);
    api.setLocale(all.join(",")).catch(() => {});
    // The welcome Premium and invitations: the server's daily call (days of use, networks).
    referral.load().then(() => referral.opened(this.connected.filter((n) => !n.paused).length));
    // A message's notification was clicked: its chat opens (the shell brought the window up).
    onShellEvent<string>("notification-open", (roomId) => {
      if (typeof roomId === "string" && roomId) this.open(roomId);
    });
    window.addEventListener("focus", () => (this.windowFocused = true));
    window.addEventListener("blur", () => (this.windowFocused = false));
  }

  async loadNetworks(starting = false) {
    try {
      this.networks = await m.networks();
    } catch (e) {
      if (starting) throw e;
      return;
    }
    // Each network's default account, where it has several (the engine keeps the choice).
    const multi = this.networks.filter((n) => n.logins.length > 1).map((n) => n.id);
    const pairs = await Promise.all(multi.map(async (id) => [id, await api.defaultAccount(id).catch(() => "")] as const));
    this.defaults = Object.fromEntries(pairs.filter(([, l]) => l));
  }

  /** The account used on a network when none is chosen: its default one, else the first. */
  defaultLogin(network: string): string {
    const n = this.networks.find((x) => x.id === network);
    if (!n?.logins.length) return "";
    const d = this.defaults[network];
    return d && n.logins.some((l) => l.id === d) ? d : n.logins[0].id;
  }

  async setDefaultLogin(network: string, loginId: string): Promise<boolean> {
    const ok = await this.run(() => api.setDefaultAccount(network, loginId).then(() => true));
    if (ok) this.defaults = { ...this.defaults, [network]: loginId };
    return !!ok;
  }

  async loadRooms() {
    // A failed refresh leaves the last complete inbox in place.
    await this.readRooms().catch((e) => toast(errText(e), "error"));
  }

  private async readRooms() {
    // The engine's list for "All" leaves out Discord server channels and Telegram channels
    // without a mention: each network's own list has them, for its filter.
    const nets = this.networks.filter((n) => n.logins.length).map((n) => n.id);
    const [rooms, archived, ...perNet] = await Promise.all([
      m.rooms("", false),
      m.rooms("", true),
      ...nets.map((n) => m.rooms(n, false).catch(() => [] as m.Room[])),
    ]);
    const byId = new Map(rooms.map((r) => [r.id, r]));
    for (const list of perNet) for (const r of list) if (!r.archived && !byId.has(r.id)) byId.set(r.id, r);
    // The open chat stays, whatever the lists say.
    if (this.selected && !byId.has(this.selected) && !archived.some((r) => r.id === this.selected)) {
      const r = await m.room(this.selected).catch(() => null);
      if (r && !r.archived) byId.set(r.id, r);
    }
    this.rooms = [...byId.values()];
    this.archived = archived;
    this.updateBadge();
  }

  async loadReminders() {
    this.reminders = parse<any[]>(await api.reminders().catch(() => "[]"), []);
  }

  /** Due reminders: taken from the engine's list (so they show once), then shown. */
  private async remindDue() {
    const now = Date.now();
    for (const r of this.reminders.filter((x) => x.at <= now)) {
      const taken = parse<any>(await api.reminderTake(r.id).catch(() => ""), null);
      if (taken) {
        notifyReminder(taken);
        toast("⏰ " + (taken.name ? taken.name + " · " : "") + (taken.text ?? ""));
      }
    }
    if (this.reminders.some((x) => x.at <= now)) this.loadReminders();
  }

  async loadPremium() {
    this.premium = await m.premium().catch(() => this.premium);
  }

  private updateBadge() {
    shell("set_unread", { count: this.unreadTotal, lang }).catch(() => {});
  }

  /** Re-reads the chats that changed, a few at a time (a sync sends hundreds of changes). */
  private touchRoom(id: string) {
    this.pendingRooms.add(id);
    if (this.roomTimer) return;
    this.roomTimer = setTimeout(async () => {
      this.roomTimer = null;
      const ids = [...this.pendingRooms];
      this.pendingRooms.clear();
      if (ids.length > 40) {
        await this.loadRooms();
        return;
      }
      for (const id of ids) {
        // Only a successful empty answer means the room disappeared.
        await m.room(id).then((r) => this.applyRoom(id, r)).catch(() => {});
      }
      this.updateBadge();
    }, 120);
  }

  private applyRoom(id: string, r: m.Room | null) {
    const from = (list: m.Room[]) => list.filter((x) => x.id !== id);
    if (!r) {
      this.rooms = from(this.rooms);
      this.archived = from(this.archived);
      return;
    }
    if (r.archived) {
      this.rooms = from(this.rooms);
      this.archived = upsert(this.archived, r);
    } else {
      this.archived = from(this.archived);
      this.rooms = upsert(this.rooms, r);
    }
  }

  private onChange(c: Change) {
    // A chat's copy read ahead is stale once something happens in it (the open chat keeps its own).
    if (c.room_id && c.room_id !== this.selected && ["event", "event_update", "reaction", "message_status", "hidden"].includes(c.kind)) forgetTimeline(c.room_id);
    // Contact activity (Premium): typing, presence and reads kept as each chat's timeline.
    activity.on(c, this.premium.premium, (id) => this.rooms.find((r) => r.id === id)?.name ?? "");
    switch (c.kind) {
      case "room":
        if (c.room_id) this.touchRoom(c.room_id);
        else this.loadRooms();
        break;
      case "room_deleted":
        if (c.room_id) this.applyRoom(c.room_id, null);
        if (this.selected === c.room_id) this.selected = null;
        break;
      case "accounts":
        this.loadNetworks().then(() => this.loadRooms());
        break;
      case "bridge_state":
        this.loadNetworks();
        break;
      case "typing":
        if (c.room_id) this.setTyping(c.room_id, c.data?.user_id ?? "", c.data?.timeout_ms ?? 0);
        break;
      case "notify":
        if (c.room_id) {
          notifyMessage(this, c.room_id, c.event_id ?? "");
          // The away message (off until switched on in Settings).
          const room = this.rooms.find((r) => r.id === c.room_id);
          const reading = this.windowFocused && this.view === "chats" && this.selected === c.room_id;
          pro.onMessage(room, c.event_id ?? "", this.premium.premium, reading, room?.name ?? "");
        }
        break;
      case "call":
        this.onCall(c.data);
        break;
      case "premium":
        this.loadPremium();
        break;
      case "discord_modal":
        this.modal = { name: "discord-modal", arg: { room: c.room_id, modal: c.data } };
        break;
    }
  }

  private setTyping(room: string, user: string, timeout: number) {
    const key = room + "\u0000" + user;
    const list = (this.typing[room] ?? []).filter((u) => u !== user);
    clearTimeout(this.typingTimers.get(key));
    if (timeout > 0) {
      this.typing = { ...this.typing, [room]: [...list, user] };
      this.typingTimers.set(
        key,
        setTimeout(() => this.setTyping(room, user, 0), Math.min(timeout, 15_000)),
      );
    } else {
      this.typing = { ...this.typing, [room]: list };
    }
  }

  private onCall(d: any) {
    if (!d?.id) return;
    const info: CallInfo = {
      id: d.id,
      network: d.network ?? "",
      state: d.state ?? "",
      name: d.name ?? "",
      video: !!d.video,
      outgoing: !!d.outgoing,
      reason: d.reason ?? "",
      emojis: d.emojis ?? "",
      audio: d.audio !== false,
      camera: d.camera ?? !!d.video,
      peerVideo: d.peer_video ?? !!d.video,
      videoRequest: !!d.video_request,
      muted: this.call?.id === d.id ? (this.call?.muted ?? false) : false,
    };
    // A call that came too late to ring (the engine's "missed"): never the current call.
    if (info.state === "missed") return;
    if (this.call && this.call.id !== info.id && this.call.state !== "ended") return; // one call at a time
    this.call = info;
    // A focus mode on: only calls it lets through bring the window up.
    if (info.state === "ringing" && !info.outgoing && focus.letsCall(info.network, info.name, this.rooms)) {
      // It rings: the call used to show without a sound, easy to miss behind other windows.
      startRing(info.id);
      notifyCall(info.name || networkName(info.network), info.video, networkName(info.network));
      if (inTauri) {
        const w = getCurrentWindow();
        w.show().then(() => w.setFocus()).catch(() => {});
      }
    } else if (info.state !== "ringing" || info.outgoing) stopRing();
    if (info.state === "ended") {
      setTimeout(() => {
        if (this.call?.id === info.id && this.call.state === "ended") this.call = null;
      }, 2500);
    }
  }

  open(roomId: string, eventId: string | null = null) {
    this.view = "chats";
    this.selected = roomId;
    this.focusEvent = eventId;
  }

  /** One step back, as the phone's back button: the open player or dialog, the chat's info
   *  panel, a screen other than the chats, the archived list, then the open chat (narrow
   *  window: back to the list). Bound to the mouse's back button, Alt+← and Escape: the
   *  webview's own history is empty, so those did nothing. False when nowhere to go back to. */
  goBack(narrow: boolean): boolean {
    if (this.snapPlayer) this.snapPlayer = null;
    else if (this.modal) this.modal = null;
    else if (this.infoOpen) this.infoOpen = false;
    else if (this.view !== "chats") this.view = "chats";
    else if (this.filter === "archived") this.filter = "all";
    else if (this.selected && narrow) this.selected = null;
    else return false;
    return true;
  }

  /** An action on the engine that reports its failure to the user. */
  async run<T>(f: () => Promise<T>, ok?: string): Promise<T | undefined> {
    try {
      const r = await f();
      if (ok) toast(ok);
      return r;
    } catch (e) {
      toast(errText(e), "error");
      return undefined;
    }
  }

  accountName(network: string, loginId: string): string {
    const n = this.networks.find((x) => x.id === network);
    const l = n?.logins.find((x) => x.id === loginId);
    return l?.name || networkName(network);
  }

  /** Several accounts on this network: chats say which one they're on. */
  multiAccount(network: string): boolean {
    return (this.networks.find((x) => x.id === network)?.logins.length ?? 0) > 1;
  }
}

function upsert(list: m.Room[], r: m.Room): m.Room[] {
  const i = list.findIndex((x) => x.id === r.id);
  if (i < 0) return [r, ...list];
  const copy = list.slice();
  copy[i] = r;
  return copy;
}

export const app = new AppState();
export { api };
