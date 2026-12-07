// Long descriptions folded to one line in the settings (`.fold` containers, styled in app.css):
// the ones that don't fit are marked `.cut` (a pointer, an ellipsis) and a click unfolds them.

const SELECTOR = ".fold .row .grow .sub, .fold .row > .sub, .fold .note";

function mark() {
  for (const el of document.querySelectorAll<HTMLElement>(SELECTOR)) {
    if (el.classList.contains("open")) continue;
    el.classList.toggle("cut", el.scrollHeight > el.clientHeight + 1);
  }
}

export function installFold() {
  let queued = false;
  const later = () => {
    if (queued) return;
    queued = true;
    requestAnimationFrame(() => {
      queued = false;
      mark();
    });
  };
  new MutationObserver(later).observe(document.body, { childList: true, subtree: true, characterData: true });
  window.addEventListener("resize", later);
  document.addEventListener("click", (e) => {
    const el = (e.target as HTMLElement).closest?.<HTMLElement>(SELECTOR);
    if (!el || !(el.classList.contains("cut") || el.classList.contains("open"))) return;
    // Unfolding a line isn't a press on the row's control.
    e.preventDefault();
    e.stopPropagation();
    el.classList.toggle("open");
    el.classList.toggle("cut", !el.classList.contains("open"));
  }, true);
  later();
}
