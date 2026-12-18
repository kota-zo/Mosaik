// Network names and colours (as the Android app's Networks object), and media addresses.

import { convertFileSrc } from "@tauri-apps/api/core";
import { inTauri } from "./transport";

export const NETWORK_NAMES: Record<string, string> = {
  whatsapp: "WhatsApp",
  messenger: "Messenger",
  instagram: "Instagram",
  telegram: "Telegram",
  discord: "Discord",
  snapchat: "Snapchat",
  tiktok: "TikTok",
  signal: "Signal",
  linkedin: "LinkedIn",
  sms: "SMS",
  rcs: "RCS",
};

export const NETWORK_COLORS: Record<string, string> = {
  whatsapp: "#25D366",
  messenger: "#0084FF",
  instagram: "#E1306C",
  telegram: "#2AABEE",
  discord: "#5865F2",
  snapchat: "#F7D300",
  tiktok: "#FE2C55",
  signal: "#3A76F0",
  linkedin: "#0A66C2",
  sms: "#34B95A",
  rcs: "#1A73E8",
};

/** The networks shown to everyone; the others (LinkedIn…) only with Labs' experimental networks on. */
export const CORE_NETWORKS = new Set(["whatsapp", "instagram", "messenger", "telegram", "signal", "discord", "snapchat", "tiktok", "sms", "rcs"]);

export const networkName = (id: string) => NETWORK_NAMES[id] ?? id;
export const networkColor = (id: string) => NETWORK_COLORS[id] ?? "#8E8E93";

/** The address the UI loads a picture, video or voice note from: the engine resolves the
 *  network's media address (mxc://, an https CDN address…) to a file, downloading it once. */
export function mediaSrc(uri: string | undefined | null): string {
  if (!uri) return "";
  if (uri.startsWith("data:") || uri.startsWith("blob:")) return uri;
  if (!inTauri) return uri.startsWith("http") ? uri : "";
  return convertFileSrc(uri, "mosaik-media");
}

/** A file the user picked (pickFiles, a drop), shown before it is sent. */
export async function localFileSrc(path: string): Promise<string> {
  if (!inTauri) return "";
  return convertFileSrc("file:" + path, "mosaik-media");
}

/** A feed video (Instagram Reels, TikTok), streamed by the shell with the headers its server
 *  wants. */
export function remoteVideoSrc(url: string | undefined | null): string {
  if (!url) return "";
  if (!inTauri) return url;
  return convertFileSrc("remote:" + url, "mosaik-media");
}

/** A picked file as a `blob:` address of the page's own origin: drawn on a canvas (a sticker,
 *  a story), it doesn't taint it, as a `mosaik-media:` picture of another origin would. */
export async function localBlobSrc(path: string): Promise<string> {
  if (!inTauri) return "";
  const res = await fetch(await localFileSrc(path));
  if (!res.ok) throw new Error(await res.text());
  return URL.createObjectURL(await res.blob());
}
