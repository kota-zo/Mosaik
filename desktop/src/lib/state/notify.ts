// Desktop notifications for new messages (the engine's "notify" change): the chat's name and
// the message, unless the chat is on screen or the user hid previews. A click on one opens its
// chat (the shell's `notification-open` event, main.rs), where the system reports the click.

import { isPermissionGranted, removeActive, requestPermission, sendNotification } from "@tauri-apps/plugin-notification";
import * as m from "../engine/models";
import { inTauri } from "../engine/transport";
import { t } from "../i18n";
import { previewOf } from "../util/preview";
import { focus } from "./focus.svelte";

let allowed: boolean | null = null;

/** The notifications shown for each chat, to take them away once it is read here. */
const shown = new Map<string, number[]>();
let nextId = Math.floor(Math.random() * 1_000_000_000);

async function permitted(): Promise<boolean> {
  if (!inTauri) return false;
  if (allowed === null) {
    allowed = await isPermissionGranted();
    if (!allowed) allowed = (await requestPermission()) === "granted";
  }
  return allowed;
}

export async function notifyMessage(
  app: { selected: string | null; windowFocused: boolean; prefs: { previews: boolean; snapsInAll: boolean } },
  roomId: string,
  eventId: string,
) {
  if (app.selected === roomId && app.windowFocused) return;
  if (!(await permitted())) return;
  const room = await m.room(roomId).catch(() => null);
  if (!room || room.muted) return;
  // A focus mode on: only the chats it lets through pop up (the others wait in the inbox).
  if (!focus.lets(room)) return;
  const msgs = await m.timeline(roomId, 0, 8).catch(() => []);
  const msg = msgs.find((x) => x.id === eventId) ?? msgs[msgs.length - 1];
  // Snaps, as the Android app: not notified unless they show in "All" (Settings), never while
  // still encrypted (the engine notifies again once readable), and never as a "Photo".
  let snap = false;
  if (room.network === "snapchat" && msg) {
    const meta = msg.content?.["com.omnichat.snap"];
    if (meta?.kind === "encrypted") return;
    snap = meta?.kind === "photo" || meta?.kind === "video" || !!msg.content?.["com.omnichat.view_once"];
    const aboutSnap = m.msgType(msg) === "m.notice" && /snap/i.test(msg.content?.body ?? "");
    if ((snap || aboutSnap) && !app.prefs.snapsInAll) return;
  }
  let body = t("New message");
  if (snap) body = t("New Snap");
  else if (app.prefs.previews && msg) body = (room.is_dm || !msg.sender_name ? "" : msg.sender_name + ": ") + previewOf(msg);
  // Only the chat's ID goes with it (for the click), never more of the message.
  const id = nextId++ % 2_000_000_000;
  shown.set(roomId, [...(shown.get(roomId) ?? []), id].slice(-20));
  sendNotification({ id, title: room.name || t("New message"), body, extra: { roomId } });
}

/** The chat is on screen: its notifications leave the system's list (where it allows it). */
export function clearNotifications(roomId: string) {
  const ids = shown.get(roomId);
  if (!ids || !inTauri) return;
  shown.delete(roomId);
  removeActive(ids.map((id) => ({ id }))).catch(() => {});
}

/** A reminder that is due (the engine's `reminder_take`): shown as a notification. */
export async function notifyReminder(r: { name?: string; text?: string }) {
  if (!(await permitted())) return;
  sendNotification({ title: "⏰ " + (r.name || t("Reminder")), body: r.text || t("Reminder") });
}

/** An incoming call: a notification as well as the ring, for a window hidden behind others. */
export async function notifyCall(name: string, video: boolean, network: string) {
  if (!(await permitted())) return;
  sendNotification({ title: name, body: (video ? t("Incoming video call") : t("Incoming voice call")) + " · " + network });
}
