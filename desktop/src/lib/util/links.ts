// Links from messages, previews and bots are the sender's: only web addresses are kept (never
// `javascript:`, `file:` or an app's scheme), and they open in the system's browser.

import { openUrl } from "@tauri-apps/plugin-opener";
import { inTauri } from "../engine/transport";

/** The address if it is an http(s) one, else undefined (the link then has no target). */
export function webHref(url: string | null | undefined): string | undefined {
  if (!url) return undefined;
  try {
    const u = new URL(url);
    return u.protocol === "https:" || u.protocol === "http:" ? u.href : undefined;
  } catch {
    return undefined;
  }
}

/** Opens a web address in the system's browser (anything else is ignored). */
export function openWeb(url: string | null | undefined) {
  const href = webHref(url);
  if (!href) return;
  if (inTauri) openUrl(href).catch(() => {});
  else window.open(href, "_blank", "noopener");
}
