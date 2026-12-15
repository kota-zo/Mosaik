// The engine's answers as typed objects: the same reading as the Android app's Repo.kt.
// Engine method names and arguments live in api.gen.ts (generated); this file only gives
// them shape, so a change of the engine's API touches api.gen.ts first, then this file.

import * as api from "./api.gen";
import { parse } from "./transport";
import type { PollLimits } from "../util/polls";

export { api };

// ---- Networks and accounts ----

export interface Login {
  id: string;
  name: string;
  state: string;
  /** Runs on the paired phone (WhatsApp, Signal, SMS…): this computer reads and writes through it. */
  via_phone?: boolean;
  /** "open_elsewhere" (Snapchat: another session holds the key that reads the chats),
   *  "phone_inactive" (WhatsApp: the phone has been offline long). */
  warning?: string;
}
export interface Flow {
  id: string;
  name: string;
  description: string;
  kind: string;
  recommended: boolean;
}
export interface NetworkInfo {
  id: string;
  name: string;
  note: string;
  setup_error: string;
  logins: Login[];
  flows: Flow[];
  paused: boolean;
}

export async function networks(): Promise<NetworkInfo[]> {
  return parse<any[]>(await api.networks(), []).map((n) => ({
    id: n.id,
    name: n.name ?? n.id,
    note: n.note ?? "",
    setup_error: n.setup_error ?? "",
    logins: n.logins ?? [],
    flows: n.flows ?? [],
    paused: !!n.paused,
  }));
}

export interface Caps {
  mute?: boolean;
  mark_unread?: boolean;
  start_chat?: boolean;
  contacts?: boolean;
  search_users?: boolean;
  create_group?: boolean;
  block?: boolean;
  delete?: boolean;
  disappear?: boolean;
  polls?: boolean;
  /** What the chat's polls allow (polls.rs `caps`). */
  poll?: PollLimits;
  message_requests?: boolean;
  send_text?: boolean;
  send_media?: boolean;
  send_snap?: boolean;
  stories?: boolean;
  post_story?: boolean;
  rename?: boolean;
  topic?: boolean;
  avatar?: boolean;
  members?: boolean;
  leave?: boolean;
  view_once?: boolean;
  invite_link?: boolean;
  new_topic?: boolean;
  blocked?: boolean;
  edit_caption?: boolean;
  [k: string]: unknown;
  /** WhatsApp: events made and answered here, invites to the user's groups, business answers. */
  events?: boolean;
  group_invite?: boolean;
  answers?: boolean;
}

const capsCache = new Map<string, Caps>();
export async function capabilities(network: string): Promise<Caps> {
  if (!capsCache.has(network)) capsCache.set(network, parse<Caps>(await api.networkCapabilities(network), {}));
  return capsCache.get(network)!;
}

// ---- Login steps (bridgev2's shape) ----

export interface LoginField {
  type: string;
  id: string;
  name?: string;
  description?: string;
  pattern?: string;
  default_value?: string;
  options?: string[];
}
export interface CookieFieldSpec {
  id: string;
  required?: boolean;
  sources?: { type: string; name: string; cookie_domain?: string }[];
}
export interface LoginStep {
  type: "user_input" | "cookies" | "display_and_wait" | "complete" | string;
  step_id: string;
  instructions?: string;
  /** The parts of `instructions` when it is a template ("%1$s"). */
  instructions_args?: string[];
  user_input?: { fields: LoginField[] };
  cookies?: { url: string; user_agent?: string; wait_for_url_pattern?: string; fields: CookieFieldSpec[]; initial_cookies?: { name: string; value: string; domain: string }[] };
  display_and_wait?: { type: "qr" | "code" | "emoji" | "nothing" | string; data?: string; image_url?: string };
  complete?: { user_login_id?: string };
}
export interface LoginState {
  session_id: string;
  network: string;
  step: LoginStep;
}

export const startLogin = async (network: string, flow: string) => parse<LoginState>(await api.startLogin(network, flow), null as any);
export const submitLogin = async (session: string, input: Record<string, string>) =>
  parse<LoginState>(await api.submitLogin(session, JSON.stringify(input)), null as any);
export const waitLogin = async (session: string) => parse<LoginState>(await api.waitLogin(session), null as any);

// ---- Chats ----

export interface Room {
  id: string;
  network: string;
  name: string;
  avatar: string;
  is_dm: boolean;
  last_ts: number;
  unread: number;
  marked_unread: boolean;
  muted: boolean;
  preview: string;
  preview_from: string;
  preview_mine: boolean;
  /** The last line's text when the engine wrote it: `{t, a?, r?}` (util/said.ts). */
  preview_i18n: any;
  /** The last line is a group's system line: its `com.omnichat.notice`. */
  preview_notice: any;
  pinned: boolean;
  archived: boolean;
  community: string;
  community_id: string;
  community_avatar: string;
  online: boolean;
  request: boolean;
  login_id: string;
  server: string;
  mention_unread: number;
  channel: string;
  channel_type: number;
  channel_pos: number;
  category: string;
  category_pos: number;
  server_pos: number;
  has_new: boolean;
  preview_status: string;
  first_unread: string;
  preview_read: boolean;
  tags: string[];
  is_community: boolean;
  snaps_new: number;
  last_is_snap: boolean;
  /** Snapchat: something besides Snaps and notices about them (a text, a call). */
  has_chat: boolean;
  /** Snapchat: when the last of those was (0: never, -1: the engine doesn't say). */
  last_chat_ts: number;
  snap_audio: boolean;
  snaps_phone: number;
  chats_new: number;
  read_here_only: boolean;
  ghost: boolean;
  history_start: boolean;
  community_role: string;
}

export function roomOf(o: any): Room {
  return {
    id: o.id,
    network: o.network ?? "",
    name: o.name ?? "",
    avatar: o.avatar ?? "",
    is_dm: !!o.is_dm,
    last_ts: o.last_ts ?? 0,
    unread: o.unread ?? 0,
    marked_unread: !!o.marked_unread,
    muted: !!o.muted,
    preview: o.preview ?? "",
    preview_from: o.preview_from ?? "",
    preview_mine: !!o.preview_mine,
    preview_i18n: o.preview_i18n ?? null,
    preview_notice: o.preview_notice ?? null,
    pinned: !!o.pinned,
    archived: !!o.archived,
    community: o.community ?? "",
    community_id: o.community_id ?? "",
    community_avatar: o.community_avatar ?? "",
    online: !!o.online,
    request: !!o.request,
    login_id: o.login_id ?? "",
    server: o.server ?? "",
    mention_unread: o.mention_unread ?? 0,
    channel: o.channel ?? "",
    channel_type: o.channel_type ?? 0,
    channel_pos: o.channel_pos ?? 0,
    category: o.category ?? "",
    category_pos: o.category_pos ?? -1,
    server_pos: o.server_pos ?? -1,
    has_new: !!o.has_new,
    preview_status: o.preview_status ?? "",
    first_unread: o.first_unread ?? "",
    preview_read: !!o.preview_read,
    tags: (o.tags ?? []).filter((t: string) => !!t),
    is_community: !!o.is_community,
    snaps_new: o.snaps_new ?? 0,
    last_is_snap: !!o.last_is_snap,
    has_chat: o.has_chat ?? true,
    last_chat_ts: o.last_chat_ts ?? -1,
    snap_audio: !!o.snap_audio,
    snaps_phone: o.snaps_phone ?? 0,
    chats_new: o.chats_new ?? 0,
    read_here_only: !!o.read_here_only,
    ghost: !!o.ghost,
    history_start: !!o.history_start,
    community_role: o.community_role ?? "",
  };
}

/** Something new in the chat (Snapchat counts Snaps and chats apart). */
export function hasUnread(r: Room): boolean {
  return r.marked_unread || (r.network === "snapchat" ? r.snaps_new + r.snaps_phone + r.chats_new > 0 : r.unread > 0);
}

/** In "All": every chat but server channels and Telegram communities (unless mentioned). */
/** A Snapchat chat of Snaps only: nothing in it but Snaps (opened or not) and notices about them. */
export function isSnapOnly(r: Room): boolean {
  return r.network === "snapchat" && !r.has_chat && r.chats_new === 0 && !r.marked_unread;
}

/** How long a Snapchat chat stays in "All" after its last chat, when only Snaps follow: 3 days. */
const SNAP_QUIET_MS = 3 * 24 * 3600_000;

/** A Snapchat chat with nothing but Snaps for 3 days (or ever), and no chat waiting to be read. */
export function isSnapQuiet(r: Room): boolean {
  if (isSnapOnly(r)) return true;
  if (r.network !== "snapchat" || r.chats_new > 0 || r.marked_unread || r.pinned || r.last_chat_ts < 0) return false;
  return Date.now() - r.last_chat_ts >= SNAP_QUIET_MS;
}

/** Unread, as "All" counts it: Snaps only when the user shows them there. */
export function unreadInAll(r: Room, withSnaps: boolean): boolean {
  if (r.network === "snapchat" && !withSnaps) return r.marked_unread || r.chats_new > 0;
  return hasUnread(r);
}

export function inAll(r: Room): boolean {
  return (r.server === "" && !r.is_community) || r.mention_unread > 0;
}

export async function rooms(network = "", archived = false, limit = 2000): Promise<Room[]> {
  return parse<any[]>(await api.listRooms(network, limit, archived), []).map(roomOf);
}

export async function room(id: string): Promise<Room | null> {
  const o = parse<any>(await api.getRoom(id), null);
  return o && o.id ? roomOf(o) : null;
}

export interface Member {
  id: string;
  name: string;
  avatar: string;
  power?: number;
  role?: string;
  [k: string]: unknown;
}
export interface RoomInfo {
  id: string;
  network: string;
  name: string;
  topic: string;
  avatar: string;
  is_dm: boolean;
  muted: boolean;
  community: string;
  community_id: string;
  disappear_ms: number;
  members: Member[];
  other: Member | null;
  children: Room[];
  caps: Caps;
  blocked: boolean;
  [k: string]: unknown;
}

function memberOf(m: any): Member {
  return { ...m, id: m.id ?? m.user_id ?? "", name: m.name ?? m.displayname ?? m.display_name ?? "", avatar: m.avatar ?? m.avatar_url ?? "" };
}

export async function roomInfo(id: string): Promise<RoomInfo> {
  const o = parse<any>(await api.roomInfo(id), {});
  return {
    ...o,
    id: o.id ?? id,
    network: o.network ?? "",
    name: o.name ?? "",
    topic: o.topic ?? "",
    avatar: o.avatar ?? "",
    is_dm: !!o.is_dm,
    muted: !!o.muted,
    community: o.community ?? "",
    community_id: o.community_id ?? "",
    disappear_ms: o.disappear_ms ?? 0,
    members: (o.members ?? []).map(memberOf),
    other: o.other ? memberOf(o.other) : null,
    children: (o.children ?? []).map(roomOf),
    caps: o.caps ?? {},
    blocked: !!o.blocked,
  };
}

// ---- Messages ----

export interface Reaction {
  key: string;
  count: number;
  mine: boolean;
  my_event: string;
  events: string[];
}

export interface Message {
  id: string;
  sender: string;
  sender_name: string;
  mine: boolean;
  ts: number;
  content: any;
  edited: boolean;
  /** Deleted, and nothing kept of it. */
  redacted: boolean;
  /** Deleted by its sender, still shown (Premium keeps what others delete). */
  deleted: boolean;
  status: string;
  status_msg: string;
  reactions: Reaction[];
  read: boolean;
  starred: boolean;
}

export function messageOf(o: any): Message {
  const kept = o.redacted ? o.kept : null;
  return {
    id: o.id,
    sender: o.sender ?? "",
    sender_name: o.sender_name ?? "",
    mine: !!o.mine,
    ts: o.ts ?? 0,
    content: kept ?? o.content ?? {},
    edited: !!o.edited,
    redacted: !!o.redacted && !kept,
    deleted: !!kept,
    status: o.status ?? "",
    status_msg: o.status_msg ?? "",
    reactions: (o.reactions ?? []).map((r: any) => ({
      key: r.key,
      count: r.count ?? 1,
      mine: !!r.mine,
      my_event: r.my_event ?? "",
      events: r.events ?? [],
    })),
    read: !!o.read,
    starred: !!o.starred,
  };
}

export async function timeline(roomId: string, beforeTs = 0, limit = 50): Promise<Message[]> {
  return parse<any[]>(await api.timeline(roomId, beforeTs, limit), []).map(messageOf);
}

export const msgType = (m: Message): string => m.content?.msgtype ?? "";
export const isSticker = (m: Message) => m.content?.type === "m.sticker" || m.content?.msgtype === "m.sticker";
export const replyTo = (m: Message): string => m.content?.["m.relates_to"]?.["m.in_reply_to"]?.event_id ?? "";
export const isVoice = (m: Message) => msgType(m) === "m.audio" && !!m.content?.["org.matrix.msc3245.voice"];
export const pollOf = (m: Message) => m.content?.["org.matrix.msc3381.poll.start"] ?? null;
export const mediaUrlOf = (m: Message): string => m.content?.url ?? m.content?.file?.url ?? "";

// ---- Search ----

export interface SearchHit {
  room_id: string;
  room_name: string;
  network: string;
  event_id: string;
  ts: number;
  sender_name: string;
  body: string;
  snippet: string;
  in_transcript: boolean;
}

export async function search(query: string, limit = 60): Promise<SearchHit[]> {
  return parse<any[]>(await api.search(query, limit), []).map((o) => ({
    room_id: o.room_id,
    room_name: o.room_name ?? "",
    network: o.network ?? "",
    event_id: o.event_id ?? "",
    ts: o.ts ?? 0,
    sender_name: o.sender_name ?? "",
    body: o.body ?? "",
    snippet: o.snippet ?? "",
    in_transcript: !!o.in_transcript,
  }));
}

// ---- Stories and statuses ----

export interface StatusItem {
  id: string;
  ts: number;
  content: any;
  seen: boolean;
}
export interface StatusGroup {
  room_id: string;
  sender: string;
  sender_name: string;
  avatar: string;
  network: string;
  all_seen: boolean;
  latest_ts: number;
  items: StatusItem[];
  close_friends?: boolean;
  /** The account the stories were read with (Snapchat). */
  login?: string;
}

export async function statuses(): Promise<StatusGroup[]> {
  return parse<any[]>(await api.statuses(), []).map((g) => ({
    room_id: g.room_id ?? "",
    sender: g.sender ?? "",
    sender_name: g.sender_name ?? "",
    avatar: g.avatar ?? "",
    network: g.network ?? "",
    all_seen: !!g.all_seen,
    latest_ts: g.latest_ts ?? 0,
    items: (g.items ?? []).map((i: any) => ({ id: i.id, ts: i.ts ?? 0, content: i.content ?? {}, seen: !!i.seen })),
  }));
}

/** One Snapchat account's friends' stories (`loginId` "" for the first account). */
export async function snapStories(loginId = ""): Promise<StatusGroup[]> {
  return parse<any[]>(await api.snapchatStories(loginId), []).map((g) => ({
    login: loginId,
    room_id: "",
    sender: g.sender ?? "",
    sender_name: g.sender_name ?? "",
    avatar: g.avatar ?? "",
    network: "snapchat",
    all_seen: !!g.all_seen,
    latest_ts: g.latest_ts ?? 0,
    items: (g.items ?? []).map((i: any) => ({ id: i.id, ts: i.ts ?? 0, content: i.content ?? {}, seen: !!i.seen })),
  }));
}

// ---- Contacts ----

export interface Contact {
  id: string;
  name: string;
  avatar: string;
  identifiers: string[];
  dm_room: string;
}
export const contactOf = (o: any): Contact => ({
  id: o.id ?? "",
  name: o.name ?? "",
  avatar: o.avatar_url ?? o.avatar ?? "",
  identifiers: o.identifiers ?? [],
  dm_room: o.dm_room_mxid ?? "",
});
export async function contacts(network: string): Promise<Contact[]> {
  return parse<any[]>(await api.contacts(network), []).map(contactOf);
}
export async function searchUsers(network: string, q: string): Promise<Contact[]> {
  return parse<any[]>(await api.searchUsers(network, q), []).map(contactOf);
}

// ---- Settings ----

export interface Ghost {
  read: boolean;
  typing: boolean;
  online: boolean;
  stories: boolean;
  view_once: boolean;
}
export async function ghost(): Promise<Ghost> {
  const o = parse<any>(await api.ghost(), {});
  return { read: !!o.read, typing: !!o.typing, online: !!o.online, stories: !!o.stories, view_once: !!o.view_once };
}
export const setGhost = (g: Ghost) => api.setGhost(JSON.stringify(g));

export interface Premium {
  premium: boolean;
  plan?: string;
  until?: number;
  trial?: boolean;
  [k: string]: unknown;
}
export async function premium(): Promise<Premium> {
  const o = parse<any>(await api.premiumStatus(), {});
  return { ...o, premium: !!(o.premium ?? o.active) };
}

export interface ScheduledMessage {
  id: number;
  room_id: string;
  kind: string;
  body: string;
  path: string;
  send_at: number;
  state: string;
  error: string;
}
export async function scheduled(roomId = ""): Promise<ScheduledMessage[]> {
  return parse<any[]>(await api.scheduled(roomId), []).map((o) => ({
    id: o.id,
    room_id: o.room_id ?? "",
    kind: o.kind ?? "",
    body: o.body ?? "",
    path: o.path ?? "",
    send_at: o.send_at ?? 0,
    state: o.state ?? "",
    error: o.error ?? "",
  }));
}
