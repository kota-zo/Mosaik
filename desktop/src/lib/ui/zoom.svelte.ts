// The interface's size (Ctrl + / Ctrl − / Ctrl 0, or Settings): the webview's own zoom, so the
// layout's breakpoints follow it (a larger interface in a small window turns compact).
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { inTauri } from "../engine/transport";

export const ZOOMS = [0.8, 0.9, 1, 1.1, 1.25, 1.4, 1.6];
const KEY = "mosaik.zoom";

export const ui = $state({ zoom: ZOOMS.includes(Number(localStorage.getItem(KEY))) ? Number(localStorage.getItem(KEY)) : 1 });

function apply() {
  if (inTauri) getCurrentWebview().setZoom(ui.zoom).catch(() => {});
  else (document.documentElement.style as any).zoom = String(ui.zoom);
}

export function setZoom(z: number) {
  ui.zoom = z;
  localStorage.setItem(KEY, String(z));
  apply();
}

/** One step larger (1), smaller (-1), or back to 100 % (0). */
export function zoomStep(dir: number) {
  if (dir === 0) return setZoom(1);
  const i = ZOOMS.indexOf(ui.zoom);
  setZoom(ZOOMS[Math.max(0, Math.min(ZOOMS.length - 1, (i < 0 ? 2 : i) + dir))]);
}

export function installZoom() {
  if (ui.zoom !== 1) apply();
}
