// The composer's formatting, as on Android (RichText.kt, FormatBar): markers put around the
// selection, list items and links, each network offering only what it formats when sending.

/** What a network formats (none: no formatting bar). */
export function formatsOf(network: string): Set<string> {
  switch (network) {
    case "whatsapp":
      return new Set(["bold", "italic", "strike", "code", "block", "quote", "bullets", "numbers"]);
    case "telegram":
      return new Set(["bold", "italic", "strike", "code", "block", "quote", "spoiler", "link"]);
    case "discord":
      return new Set(["bold", "italic", "strike", "code", "block", "quote", "spoiler", "link", "bullets", "numbers"]);
    case "signal":
      return new Set(["bold", "italic", "strike", "code", "spoiler"]);
    default:
      return new Set();
  }
}

/** A text and its selection after a formatting action. */
export interface Edit {
  text: string;
  start: number;
  end: number;
}

/** Puts the selection between `open` and `close`, or takes them away when already there. */
export function wrap(text: string, start: number, end: number, open: string, close = open): Edit {
  const wrapped = start >= open.length && text.slice(start - open.length, start) === open && text.slice(end, end + close.length) === close;
  if (wrapped) {
    return { text: text.slice(0, start - open.length) + text.slice(start, end) + text.slice(end + close.length), start: start - open.length, end: end - open.length };
  }
  return { text: text.slice(0, start) + open + text.slice(start, end) + close + text.slice(end), start: start + open.length, end: end + open.length };
}

/** The selection as a code block, its fences on their own lines. */
export function block(text: string, start: number, end: number): Edit {
  return { text: text.slice(0, start) + "```\n" + text.slice(start, end) + "\n```" + text.slice(end), start: start + 4, end: end + 4 };
}

function lineStart(text: string, start: number): number {
  if (start === 0) return 0;
  const i = text.lastIndexOf("\n", start - 1);
  return i < 0 ? 0 : i + 1;
}

/** Each selected line quoted ("> "). */
export function quote(text: string, start: number, end: number): Edit {
  const s = lineStart(text, start);
  const quoted = text.slice(s, end).split("\n").map((l) => "> " + l).join("\n");
  return { text: text.slice(0, s) + quoted + text.slice(end), start: s, end: s + quoted.length };
}

/** Each selected line as a list item ("- " or "1. ", "2. "…), or back to plain lines. */
export function list(text: string, start: number, end: number, numbered: boolean): Edit {
  const s = lineStart(text, start);
  const lines = text.slice(s, end).split("\n");
  const mark = (i: number) => (numbered ? `${i + 1}. ` : "- ");
  const already = lines.every((l, i) => l.startsWith(mark(i)));
  const out = lines.map((l, i) => (already ? l.slice(mark(i).length) : mark(i) + l)).join("\n");
  return { text: text.slice(0, s) + out + text.slice(end), start: s, end: s + out.length };
}

/** The selection as a link's label, "[label](https://)", the address selected to type over;
 *  a selected address becomes its own label. */
export function link(text: string, start: number, end: number): Edit {
  const label = text.slice(start, end);
  if (/^https?:\/\//.test(label)) {
    const w = `[${label}](${label})`;
    return { text: text.slice(0, start) + w + text.slice(end), start: start + 1, end: start + 1 + label.length };
  }
  const w = `[${label}](https://)`;
  return { text: text.slice(0, start) + w + text.slice(end), start: start + label.length + 3, end: start + label.length + 11 };
}
