// A mouse wheel's notches glide instead of jumping (WebKitGTK moves a whole notch at once): the
// panel under the pointer eases to where the notches lead. A touchpad scrolls natively (it
// already glides), as do keys and the scrollbar.

const EASE = 0.2; // share of the remaining distance covered per frame
const LINE = 40; // px per line when the wheel counts lines

interface Glide {
  el: HTMLElement;
  target: number;
  /** Where the glide is (scrollTop is rounded by WebKit). */
  pos: number;
  frame: number;
}

let glide: Glide | null = null;
let touchpadUntil = 0;

function scrollable(el: HTMLElement): boolean {
  if (el.scrollHeight <= el.clientHeight + 1) return false;
  const o = getComputedStyle(el).overflowY;
  return o === "auto" || o === "scroll" || o === "overlay";
}

/** scrollTop's range: a column-reverse panel (a chat) counts up to 0 at its bottom. */
function range(el: HTMLElement): [number, number] {
  const span = el.scrollHeight - el.clientHeight;
  return getComputedStyle(el).flexDirection === "column-reverse" ? [-span, 0] : [0, span];
}

/** The nearest panel under the pointer that can still move that way. */
function panelFor(start: EventTarget | null, dy: number): HTMLElement | null {
  for (let el = start instanceof Element ? (start as HTMLElement) : null; el && el !== document.body; el = el.parentElement) {
    if (!scrollable(el)) continue;
    const [lo, hi] = range(el);
    const top = el.scrollTop;
    if ((dy > 0 && top < hi - 0.5) || (dy < 0 && top > lo + 0.5)) return el;
  }
  return null;
}

function step() {
  const g = glide;
  if (!g) return;
  const [lo, hi] = range(g.el);
  g.target = Math.min(hi, Math.max(lo, g.target));
  // Moved meanwhile by something else (content added, a jump): go on from there.
  if (Math.abs(g.el.scrollTop - g.pos) > 2) g.pos = g.el.scrollTop;
  const left = g.target - g.pos;
  if (Math.abs(left) < 0.5) {
    g.el.scrollTop = g.target;
    glide = null;
    return;
  }
  g.pos += left * EASE;
  g.el.scrollTop = g.pos;
  g.frame = requestAnimationFrame(step);
}

function onWheel(e: WheelEvent) {
  if (e.ctrlKey || e.metaKey || e.defaultPrevented) return;
  if (e.shiftKey || Math.abs(e.deltaX) > Math.abs(e.deltaY)) return;
  const now = performance.now();
  // A touchpad sends small, often fractional steps: leave it (and the rest of its gesture) native.
  if (e.deltaMode === 0 && (Math.abs(e.deltaY) < 25 || !Number.isInteger(e.deltaY))) touchpadUntil = now + 300;
  if (now < touchpadUntil) {
    if (glide) cancelAnimationFrame(glide.frame), (glide = null);
    return;
  }
  const dy = e.deltaMode === 1 ? e.deltaY * LINE : e.deltaMode === 2 ? e.deltaY * window.innerHeight : e.deltaY;
  const el = glide && glide.el.contains(e.target as Node) ? glide.el : panelFor(e.target, dy);
  if (!el) return;
  e.preventDefault();
  if (!glide || glide.el !== el) {
    if (glide) cancelAnimationFrame(glide.frame);
    glide = { el, target: el.scrollTop, pos: el.scrollTop, frame: 0 };
    glide.frame = requestAnimationFrame(step);
  }
  glide.target += dy;
}

export function installSmoothScroll() {
  if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) return;
  window.addEventListener("wheel", onWheel, { passive: false });
  // Grabbing the scrollbar or a key stops a glide where it is.
  const stop = () => glide && (cancelAnimationFrame(glide.frame), (glide = null));
  window.addEventListener("pointerdown", stop, true);
  window.addEventListener("keydown", stop, true);
}
