// Formatted messages, as on Android (RichText.kt, ChatBits.kt): the HTML of `formatted_body`
// (bold, italic, underline, strike, code, code blocks, links, quotes, spoilers, lists), the
// markers WhatsApp writes in plain text (*bold* _italic_ ~strike~ `code` ```block``` ||spoiler||),
// Discord's times in the user's own time zone, its custom emoji and its mentions as pills.
// Everything ends up as HTML built here from an allow-list: nothing of the network's HTML is
// trusted as it is.

import type { Message } from "../engine/models";
import { mediaSrc } from "../engine/networks";
import { lang, systemLocale as sys } from "../i18n";

const systemLocale = lang === "fr" ? "fr-FR" : sys;

const esc = (s: string) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");

/** Whether a message's plain text is read for markers: WhatsApp's, and one's own where the
 *  network turns them into its formatting when sending (shown so before the echo). */
function markersIn(network: string, msg: Message): boolean {
  return network === "whatsapp" || (msg.mine && (network === "telegram" || network === "discord" || network === "signal"));
}

export function markersToHtml(text: string): string | null {
  if (!/[*_~`|>[\-.]/.test(text)) return null;
  let out = "";
  let rest = text;
  let any = false;
  // Code blocks first: they can span lines.
  for (;;) {
    const open = rest.indexOf("```");
    if (open < 0) break;
    const close = rest.indexOf("```", open + 3);
    if (close < 0) break;
    const inner = rest.slice(open + 3, close);
    if (!inner.trim()) break;
    out += lines(rest.slice(0, open));
    out += "<pre><code>" + esc(inner.replace(/^\n/, "").replace(/\n$/, "")) + "</code></pre>";
    any = true;
    rest = rest.slice(close + 3).replace(/^\n/, "");
  }
  out += lines(rest);
  return any || out !== esc(text).replace(/\n/g, "<br>") ? out : null;
}

function lines(s: string): string {
  if (!s) return "";
  const ls = s.split("\n");
  let out = "";
  let i = 0;
  while (i < ls.length) {
    // "- x" and "1. x" lines: a list (the same rules as the engine's markers).
    const first = listItem(ls[i]);
    if (first) {
      const numbered = first[0] !== null;
      out += numbered ? (first[0] === 1 ? "<ol>" : `<ol start="${first[0]}">`) : "<ul>";
      while (i < ls.length) {
        const it = listItem(ls[i]);
        if (!it || (it[0] !== null) !== numbered) break;
        out += "<li>" + inline(it[1]) + "</li>";
        i++;
      }
      out += numbered ? "</ol>" : "</ul>";
      continue;
    }
    if (ls[i].startsWith("> ") || ls[i] === ">") {
      out += "<blockquote>";
      let first = true;
      while (i < ls.length && (ls[i].startsWith("> ") || ls[i] === ">")) {
        if (!first) out += "<br>";
        out += inline(ls[i].slice(2));
        first = false;
        i++;
      }
      out += "</blockquote>";
      continue;
    }
    out += inline(ls[i]);
    if (i < ls.length - 1) out += "<br>";
    i++;
  }
  return out;
}

const word = (c: string | undefined) => !!c && /[\p{L}\p{N}]/u.test(c);

/** "- x" or "3. x" at a line's start: [its number or null, the item]. */
function listItem(line: string): [number | null, string] | null {
  if (line.startsWith("- ") && line.slice(2).trim()) return [null, line.slice(2)];
  const m = /^(\d{1,9})\. (.+)$/.exec(line);
  return m && m[2].trim() ? [parseInt(m[1], 10), m[2]] : null;
}

/** "[label](https://…)" at `k`: the label, the address and where it ends. */
function linkAt(s: string, k: number): [string, string, number] | null {
  if (s[k] !== "[") return null;
  const close = s.indexOf("](", k);
  if (close < 0) return null;
  const label = s.slice(k + 1, close);
  if (!label.trim() || /[\[\]\n]/.test(label)) return null;
  const end = s.indexOf(")", close + 2);
  if (end < 0) return null;
  const url = s.slice(close + 2, end);
  if (!/^https?:\/\//i.test(url) || url.length <= 8 || /[ (]/.test(url)) return null;
  return [label, url, end + 1];
}

function inline(s: string): string {
  let out = "";
  let k = 0;
  while (k < s.length) {
    const c = s[k];
    const prev = k > 0 ? s[k - 1] : undefined;
    const ln = linkAt(s, k);
    if (ln) {
      out += `<a href="${esc(ln[1])}">` + inline(ln[0]) + "</a>";
      k = ln[2];
      continue;
    }
    if (c === "`") {
      const e = s.indexOf("`", k + 1);
      if (e > k + 1) {
        out += "<code>" + esc(s.slice(k + 1, e)) + "</code>";
        k = e + 1;
        continue;
      }
    }
    if (s.startsWith("||", k)) {
      const e = s.indexOf("||", k + 2);
      if (e > k + 2) {
        out += "<span data-mx-spoiler>" + inline(s.slice(k + 2, e)) + "</span>";
        k = e + 2;
        continue;
      }
    }
    if ((c === "*" || c === "_" || c === "~") && !(prev !== undefined && (word(prev) || prev === c))) {
      const next = s[k + 1];
      if (next !== undefined && !/\s/.test(next) && next !== c) {
        let found = -1;
        for (let e = k + 2; e < s.length; e++) {
          if (s[e] === c && !/\s/.test(s[e - 1]) && !(word(s[e + 1]) || s[e + 1] === c)) {
            found = e;
            break;
          }
        }
        if (found > 0) {
          const tag = c === "*" ? "b" : c === "_" ? "i" : "s";
          out += `<${tag}>` + inline(s.slice(k + 1, found)) + `</${tag}>`;
          k = found + 1;
          continue;
        }
      }
    }
    out += esc(c);
    k++;
  }
  return out;
}

/** Discord's times (`<t:…>`, sent written in UTC) in the user's language and time zone. */
function localTimes(msg: Message, s: string): string {
  const times: any[] = msg.content?.["com.omnichat.discord"]?.times ?? [];
  for (const t of times) {
    if (!t?.t) continue;
    const d = new Date(Number(t.ts) || 0);
    let shown: string;
    switch (t.s) {
      case "t":
        shown = d.toLocaleTimeString(systemLocale, { hour: "2-digit", minute: "2-digit" });
        break;
      case "T":
        shown = d.toLocaleTimeString(systemLocale);
        break;
      case "d":
        shown = d.toLocaleDateString(systemLocale);
        break;
      case "D":
        shown = d.toLocaleDateString(systemLocale, { dateStyle: "long" });
        break;
      case "F":
        shown = d.toLocaleString(systemLocale, { dateStyle: "full", timeStyle: "short" });
        break;
      case "R":
        shown = relative(d.getTime());
        break;
      default:
        shown = d.toLocaleString(systemLocale, { dateStyle: "long", timeStyle: "short" });
    }
    s = s.split(t.t).join(esc(shown));
  }
  return s;
}

function relative(ms: number): string {
  const rtf = new Intl.RelativeTimeFormat(lang, { numeric: "auto" });
  const diff = (ms - Date.now()) / 1000;
  const abs = Math.abs(diff);
  if (abs < 60) return rtf.format(Math.round(diff), "second");
  if (abs < 3600) return rtf.format(Math.round(diff / 60), "minute");
  if (abs < 86400) return rtf.format(Math.round(diff / 3600), "hour");
  if (abs < 86400 * 30) return rtf.format(Math.round(diff / 86400), "day");
  if (abs < 86400 * 365) return rtf.format(Math.round(diff / (86400 * 30)), "month");
  return rtf.format(Math.round(diff / (86400 * 365)), "year");
}

// ---- The allow-list ----

const KEEP = new Set(["b", "strong", "i", "em", "u", "s", "del", "strike", "code", "pre", "blockquote", "br", "p", "ul", "ol", "li", "h1", "h2", "h3", "h4", "h5", "h6", "sub", "sup", "hr"]);
const bareUrl = /(?<![\w@/])((?:https?:\/\/|www\.)[^\s<>"]+[^\s<>".,;:!?)\]'])/g;

function linkHtml(url: string, label: string): string {
  const href = url.startsWith("www.") ? "https://" + url : url;
  return `<a href="${esc(href)}" target="_blank" rel="noreferrer">${label}</a>`;
}

/** A text node: links, then Discord's emoji and pills, all escaped. */
function textHtml(text: string, msg: Message, inLink: boolean): string {
  let html = "";
  let i = 0;
  if (!inLink) {
    for (const m of text.matchAll(bareUrl)) {
      html += decorate(text.slice(i, m.index), msg);
      html += linkHtml(m[0], esc(m[0]));
      i = (m.index ?? 0) + m[0].length;
    }
  }
  return html + decorate(text.slice(i), msg);
}

function decorate(text: string, msg: Message): string {
  const d = msg.content?.["com.omnichat.discord"];
  if (!d) return esc(text);
  // Each emoji and pill as its HTML, found in one pass over the plain text (never inside the
  // HTML already made for another one).
  const parts = new Map<string, string>();
  for (const e of d.emojis ?? []) {
    if (typeof e?.t !== "string" || e.t.length <= 2 || !/^\d+$/.test(String(e.id ?? ""))) continue;
    const src = mediaSrc(`https://cdn.discordapp.com/emojis/${e.id}.${e.a ? "gif" : "webp"}?size=48`);
    parts.set(e.t, `<img class="emo" src="${esc(src)}" alt="${esc(e.t)}" title="${esc(e.t)}">`);
  }
  for (const p of d.pills ?? []) {
    if (typeof p?.t !== "string" || p.t.length <= 1 || parts.has(p.t)) continue;
    const color = typeof p.c === "string" && /^#[0-9a-f]{6}$/i.test(p.c) ? p.c : "";
    const style = color ? ` style="--pill:${color}"` : "";
    parts.set(p.t, `<span class="pill${color ? " role" : ""}"${style}>${esc(p.t)}</span>`);
  }
  if (!parts.size) return esc(text);
  const keys = [...parts.keys()].sort((a, b) => b.length - a.length);
  const re = new RegExp(keys.map((k) => k.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")).join("|"), "g");
  let html = "";
  let i = 0;
  for (const m of text.matchAll(re)) {
    html += esc(text.slice(i, m.index)) + parts.get(m[0]);
    i = (m.index ?? 0) + m[0].length;
  }
  return html + esc(text.slice(i));
}

function walk(node: Node, msg: Message, inLink = false): string {
  if (node.nodeType === Node.TEXT_NODE) return textHtml(node.textContent ?? "", msg, inLink);
  if (node.nodeType !== Node.ELEMENT_NODE) return "";
  const el = node as Element;
  const tag = el.tagName.toLowerCase();
  const inner = () => [...el.childNodes].map((c) => walk(c, msg, inLink || tag === "a")).join("");
  if (tag === "a") {
    const href = el.getAttribute("href") ?? "";
    if (/^https?:\/\//i.test(href)) return linkHtml(href, inner());
    // matrix.to mentions and the like: their text.
    return inner();
  }
  if (tag === "span" && el.hasAttribute("data-mx-spoiler")) return `<span class="spoiler" title="Spoiler">${inner()}</span>`;
  if (tag === "img") {
    const src = el.getAttribute("src") ?? "";
    const alt = el.getAttribute("alt") ?? "";
    if (/^(mxc|https):\/\//.test(src)) return `<img class="emo" src="${esc(mediaSrc(src))}" alt="${esc(alt)}" title="${esc(alt)}">`;
    return esc(alt);
  }
  if (tag === "mx-reply") return "";
  if (KEEP.has(tag)) {
    if (tag === "br" || tag === "hr") return `<${tag}>`;
    const t = tag === "strong" ? "b" : tag === "em" ? "i" : tag === "strike" || tag === "del" ? "s" : tag;
    return `<${t}>${inner()}</${t}>`;
  }
  return inner();
}

function sanitize(html: string, msg: Message): string {
  const doc = new DOMParser().parseFromString(`<body>${html}</body>`, "text/html");
  return [...doc.body.childNodes].map((n) => walk(n, msg)).join("");
}

/** A text message as HTML to show (safe: built from the allow-list). */
export function richText(msg: Message, network: string, body: string): string {
  const c = msg.content ?? {};
  let html: string | null = c.format === "org.matrix.custom.html" && c.formatted_body ? c.formatted_body : null;
  if (html == null && markersIn(network, msg)) html = markersToHtml(body);
  if (html == null) {
    // Plain text: markdown links "[label](url)" as their label, the rest as it is.
    const md = /\[([^\]\n]+)\]\((https?:\/\/[^)\s]+)\)/g;
    let out = "";
    let i = 0;
    for (const m of body.matchAll(md)) {
      out += esc(body.slice(i, m.index)).replace(/\n/g, "<br>");
      out += `<a href="${esc(m[2])}">${esc(m[1])}</a>`;
      i = (m.index ?? 0) + m[0].length;
    }
    html = out + esc(body.slice(i)).replace(/\n/g, "<br>");
  }
  return sanitize(localTimes(msg, html), msg);
}
