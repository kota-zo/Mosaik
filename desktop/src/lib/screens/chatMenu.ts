// The actions on a chat (right click in the list, the chat's header menu).

import { api, type Room } from "../engine/models";
import { t } from "../i18n";
import { app } from "../state/app.svelte";
import { pro } from "../state/pro.svelte";
import type { MenuItem } from "../ui/menu.svelte";

const HOUR = 3_600_000;

export function chatMenuItems(r: Room): MenuItem[] {
  const run = (f: () => Promise<unknown>) => () => void app.run(f);
  const items: MenuItem[] = [
    { label: r.pinned ? t("Unpin") : t("Pin"), action: run(() => api.setPinned(r.id, !r.pinned)) },
    r.unread > 0 || r.marked_unread
      ? { label: t("Mark as read"), action: run(async () => (r.marked_unread ? api.setMarkedUnread(r.id, false) : api.markRead(r.id, ""))) }
      : { label: t("Mark as unread"), action: run(() => api.setMarkedUnread(r.id, true)) },
    { separator: true, label: "" },
  ];
  if (r.muted) items.push({ label: t("Unmute"), action: run(() => api.setMuted(r.id, 0)) });
  else
    items.push(
      { label: t("Mute for 8 hours"), action: run(() => api.setMuted(r.id, Date.now() + 8 * HOUR)) },
      { label: t("Mute for a week"), action: run(() => api.setMuted(r.id, Date.now() + 7 * 24 * HOUR)) },
      { label: t("Mute always"), action: run(() => api.setMuted(r.id, -1)) },
    );
  // Folders: tick or untick each, or make a new one with this chat in it.
  items.push({ separator: true, label: "" });
  for (const f of pro.folders) {
    const on = pro.inFolder(r.id, f.name, r);
    items.push({ label: (on ? "✓ " : "") + f.emoji + " " + f.name, action: () => pro.setInFolder([r.id], f.name, !on) });
  }
  items.push({ label: t("New folder…"), action: () => (app.modal = { name: "folder-edit", arg: { name: "", rooms: [r.id] } }) });
  items.push(
    { separator: true, label: "" },
    { label: (r.ghost ? "✓ " : "") + t("Ghost mode in this chat"), action: run(() => api.setRoomGhost(r.id, !r.ghost)) },
    { label: r.archived ? t("Unarchive") : t("Archive"), action: run(() => api.setArchived(r.id, !r.archived)) },
    { separator: true, label: "" },
    {
      label: t("Delete chat"),
      danger: true,
      action: () => (app.modal = { name: "delete-chat", arg: r }),
    },
  );
  return items;
}
