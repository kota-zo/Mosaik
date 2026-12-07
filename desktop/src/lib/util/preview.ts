import { isSticker, isVoice, msgType, pollOf, type Message } from "../engine/models";
import { t } from "../i18n";
import { msgSaid, noticeSentence } from "./said";

/** One line that says what a message is ("📷 Photo", its text…). */
export function previewOf(msg: Message): string {
  if (msg.redacted) return t("Message deleted");
  const poll = pollOf(msg);
  if (poll) return "📊 " + (poll.question?.["org.matrix.msc1767.text"] || poll.question?.body || t("Poll"));
  if (isSticker(msg)) return "💟 " + t("Sticker");
  // A Snap is a Snap, never "Photo" or "Video".
  const snap = msg.content?.["com.omnichat.snap"];
  if (snap && (msgType(msg) === "m.image" || msgType(msg) === "m.video")) {
    const caption = msg.content.body && msg.content.filename && msg.content.body !== msg.content.filename ? msg.content.body : "";
    return (msgType(msg) === "m.video" ? "🎥 " : "📷 ") + (caption || t("Snap"));
  }
  switch (msgType(msg)) {
    case "m.image":
      return "📷 " + (msg.content.body && msg.content.filename && msg.content.body !== msg.content.filename ? msg.content.body : t("Photo"));
    case "m.video":
      return "🎥 " + t("Video");
    case "m.audio":
      return isVoice(msg) ? "🎤 " + t("Voice message") : "🎵 " + t("Audio");
    case "m.file":
      return "📎 " + (msg.content.filename || msg.content.body || t("File"));
    case "m.location":
      return "📍 " + t("Location");
  }
  // A group's system line, a text the engine wrote: in the app's language.
  const notice = msg.content?.["com.omnichat.notice"];
  if (notice) return noticeSentence(notice, msg.mine, msg.sender_name || t("Someone"));
  return msgSaid(msg) ?? msg.content?.body ?? "";
}

/** Initials for an avatar without a picture. */
export function initials(name: string): string {
  const words = name
    .replace(/[^\p{L}\p{N}\s]/gu, " ")
    .trim()
    .split(/\s+/)
    .filter(Boolean);
  if (words.length === 0) return name.trim().slice(0, 1).toUpperCase() || "?";
  return ((words[0][0] ?? "") + (words.length > 1 ? words[words.length - 1][0] : "")).toUpperCase();
}

/** A steady colour for a name (avatars without a picture). */
export function colorFor(s: string): string {
  const palette = ["#FF9500", "#FF2D55", "#AF52DE", "#5856D6", "#007AFF", "#34C759", "#30B0C7", "#FF3B30", "#A2845E"];
  let h = 0;
  for (const c of s) h = (h * 31 + c.codePointAt(0)!) | 0;
  return palette[Math.abs(h) % palette.length];
}

export function humanSize(bytes: number): string {
  if (!bytes) return "";
  const u = ["B", "KB", "MB", "GB"];
  let i = 0;
  let n = bytes;
  while (n >= 1024 && i < u.length - 1) {
    n /= 1024;
    i++;
  }
  return `${n.toFixed(n < 10 && i > 0 ? 1 : 0)} ${u[i]}`;
}

export function duration(ms: number): string {
  const s = Math.max(0, Math.round(ms / 1000));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

/** Splits text into plain parts and links, for a bubble. */
export function linkify(text: string): { text: string; href?: string }[] {
  const out: { text: string; href?: string }[] = [];
  const re = /\b((?:https?:\/\/|www\.)[^\s<]+[^\s<.,:;"')\]!?])/gi;
  let last = 0;
  for (const mt of text.matchAll(re)) {
    const i = mt.index ?? 0;
    if (i > last) out.push({ text: text.slice(last, i) });
    const url = mt[0];
    out.push({ text: url, href: url.startsWith("http") ? url : "https://" + url });
    last = i + url.length;
  }
  if (last < text.length) out.push({ text: text.slice(last) });
  return out;
}

/** Only emoji (up to 3): shown big, without a bubble, as Apple does. */
export function bigEmoji(text: string): boolean {
  const s = text.trim();
  if (!s || s.length > 24) return false;
  const stripped = s.replace(/\p{Extended_Pictographic}|\p{Emoji_Modifier}|‍|️|\p{Regional_Indicator}/gu, "");
  if (stripped.trim() !== "") return false;
  const count = [...new Intl.Segmenter().segment(s)].filter((x) => x.segment.trim()).length;
  return count > 0 && count <= 3;
}
