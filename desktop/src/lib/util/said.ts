// Texts the engine writes in English inside messages (rust/omnicore/src/said.rs) and in its
// errors, in the app's language: the same tables and rules as the Android app (SystemNotice.kt,
// EngineTexts.kt). The person's own words are never translated.

import { lang, t } from "../i18n";
import { engineTemplates } from "../i18n.gen";
import type { Message } from "../engine/models";

/** Android's "%1$s" is the desktop's "%1". */
const key = (s: string) => s.replace(/%(\d)\$[sd]/g, "%$1");

/** Whether the table of the app's language has this text (English has no table). */
function known(s: string): boolean {
  return t(s) !== s;
}

/** `{t, a, r}`: the template, its parts and the person's words after it; null when not one. */
export function saidText(said: any): string | null {
  const tmpl = typeof said?.t === "string" ? key(said.t) : "";
  if (!tmpl) return null;
  const args: string[] = Array.isArray(said.a) ? said.a.map((a: unknown) => String(a)) : [];
  let out: string;
  if (args.length) out = t(tmpl, ...args);
  else out = known(tmpl) ? t(tmpl) : tmpl.split("\n").map((l) => t(l)).join("\n");
  return out + (typeof said.r === "string" ? said.r : "");
}

/** A message's text when the engine wrote it (a marked text, a notice, a stand-in for a message
 *  not shown here), in the app's language; null for the person's own text or nothing to change. */
export function msgSaid(msg: Message): string | null {
  if (msg.redacted) return null;
  const c = msg.content ?? {};
  const marked = saidText(c["com.omnichat.i18n"]);
  if (marked !== null) return marked;
  if (c.msgtype !== "m.notice" && !c["com.omnichat.unsupported"]) return null;
  const body = String(c.body ?? "");
  const shown = saidText({ t: body });
  return shown && shown !== body ? shown : null;
}

/** A group's system line (`com.omnichat.notice`: someone added, a call, a new name) as one
 *  sentence, as SystemNotice.kt writes it. */
export function noticeSentence(n: any, mine: boolean, who: string): string {
  const target = String(n?.target ?? "");
  const targetMe = target === "@me:omni.local";
  const targetName = String(n?.target_name ?? "");
  const text = String(n?.text ?? "");
  const said = (mineText: string, theirs: string) => (mine ? t(mineText) : t(theirs, who));
  switch (n?.kind) {
    case "member_added":
      if (targetMe && !mine) return t("%1 added you to the group", who);
      if (!targetName) return said("You added someone to the group", "%1 added someone to the group");
      return mine ? t("You added %1 to the group", targetName) : t("%1 added %2 to the group", who, targetName);
    case "member_removed":
      if (targetMe && !mine) return t("%1 removed you from the group", who);
      if (!targetName) return said("You removed someone from the group", "%1 removed someone from the group");
      return mine ? t("You removed %1 from the group", targetName) : t("%1 removed %2 from the group", who, targetName);
    case "member_left":
      return said("You left the group", "%1 left the group");
    case "member_joined":
      return said("You joined the group", "%1 joined the group");
    case "call_started":
      return said("You started a call", "%1 started a call");
    case "group_renamed":
      if (!text) return said("You changed the group name", "%1 changed the group name");
      return mine ? t("You changed the group name: %1", text) : t("%1 changed the group name: %2", who, text);
    case "group_icon":
      return said("You changed the group icon", "%1 changed the group icon");
    default:
      return said("You updated the group", "%1 updated the group");
  }
}

/** The template an engine text is written from, and its parts; null when none. */
function matchTemplate(text: string): [string, string[]] | null {
  for (const tmpl of engineTemplates) {
    const parts = key(tmpl).split(/%\d/).map((p) => p.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
    const m = new RegExp("^" + parts.join("([\\s\\S]+?)") + "$").exec(text);
    if (m) return [key(tmpl), m.slice(1)];
  }
  return null;
}

/**
 * What a failure says, in the app's language. The engine's and the desktop shell's errors come
 * as English strings: translated when the tables know them (as they are, with or without their
 * final dot or capital, or from a template), else, outside English, a plain "It didn't work"
 * (the English text goes to the console). The app's own errors are already translated.
 */
export function errText(e: unknown): string {
  const fromEngine = typeof e === "string";
  const text = String((e as any)?.message ?? e ?? "").trim();
  if (!text) return t("Something went wrong");
  if (lang === "en" || !["fr", "de", "es", "it", "pt"].includes(lang)) return text;
  const cap = text.charAt(0).toUpperCase() + text.slice(1);
  for (const k of [text, text + ".", text.replace(/\.$/, ""), cap, cap + ".", cap.replace(/\.$/, "")]) {
    if (known(k)) return t(k);
  }
  const m = matchTemplate(text);
  if (m && known(m[0])) return t(m[0], ...m[1]);
  if (!fromEngine) return text;
  console.info("untranslated error:", text);
  return t("It didn't work");
}
