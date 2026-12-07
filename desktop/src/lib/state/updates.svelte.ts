// Updates of the desktop app (the shell's updater.rs): looked for at start and once a day while
// the setting is on (Settings › About), downloaded and checked against Mosaik's signing key,
// then offered: nothing installs until the user chooses to restart.

import { inTauri, shell } from "../engine/transport";
import { errText } from "../util/said";

export interface ReadyUpdate {
  version: string;
  notes: string;
}

const DAY = 24 * 3600_000;
const LAST = "mosaik.updateCheck";

class Updates {
  /** This install updates itself (an installer from GitHub, with the key built in). */
  supported = $state(false);
  ready = $state<ReadyUpdate | null>(null);
  checking = $state(false);
  /** "Later": the bar hides until the next start. */
  later = $state(false);
  private timer: ReturnType<typeof setInterval> | null = null;

  async init(auto: boolean) {
    if (!inTauri) return;
    const s = await shell<{ supported: boolean; ready: ReadyUpdate | null }>("update_status").catch(() => null);
    this.supported = !!s?.supported;
    this.ready = s?.ready ?? null;
    this.setAuto(auto);
  }

  /** Automatic checks on or off: at start (once the app has settled), then daily. */
  setAuto(on: boolean) {
    if (this.timer) clearInterval(this.timer);
    this.timer = null;
    if (!on || !this.supported) return;
    const due = () => Date.now() - Number(localStorage.getItem(LAST) ?? 0) >= DAY;
    setTimeout(() => this.timer && this.check().catch(() => {}), 30_000);
    // Hourly look at whether a day went by (a computer asleep doesn't count the time).
    this.timer = setInterval(() => due() && this.check().catch(() => {}), 3600_000);
  }

  /** Looks for an update now: true when one is ready. Throws the reason it couldn't look. */
  async check(): Promise<boolean> {
    if (this.checking) return !!this.ready;
    this.checking = true;
    try {
      const r = await shell<ReadyUpdate | null>("update_check");
      localStorage.setItem(LAST, String(Date.now()));
      if (r) {
        this.ready = r;
        this.later = false;
      }
      return !!r;
    } catch (e) {
      throw new Error(errText(e));
    } finally {
      this.checking = false;
    }
  }

  /** Installs the update and restarts Mosaik in its new version. */
  async install(): Promise<void> {
    await shell("update_install");
  }
}

export const updates = new Updates();
