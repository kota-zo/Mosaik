// The welcome Premium and the referral programme (Android's Referral.kt). Every check is on the
// licence server; the app only tells it, once a day when Mosaik is opened, that this computer was
// used (and how many networks it has), and passes on an invitation code. The server answers with
// the figures shown on the invitation screen; the engine keeps its Premium token.

import { api } from "../engine/models";
import { parse, shell } from "../engine/transport";
import { t, tk } from "../i18n";

export interface Friend {
  days: number;
  counted: boolean;
}

export interface ReferralStatus {
  code: string;
  link: string;
  /** Unix ms when the Premium given here (welcome and rewards) ends. */
  until: number;
  invited: boolean;
  validated: boolean;
  daysUsed: number;
  pending: number;
  ok: number;
  earned: number;
  capDays: number;
  inviteeDays: number;
  referrerDays: number;
  welcomeDays: number;
  programme: boolean;
  canEnterCode: boolean;
  terms: string;
  needDays: number;
  needNetworks: number;
  friends: Friend[];
}

export interface BoardEntry {
  rank: number;
  name: string;
  n: number;
  me: boolean;
}
export interface Board {
  month: string;
  winners: number;
  bonusDays: number;
  topMonth: BoardEntry[];
  topAll: BoardEntry[];
  lastMonth: string;
  lastTop: BoardEntry[];
  me: { name: string; show: boolean; listed: boolean; month: number; all: number; rankMonth: number; rankAll: number; won: { month: string; place: number }[] } | null;
}

function statusOf(json: string): ReferralStatus {
  const o = parse<any>(json, {}) ?? {};
  return {
    code: o.code ?? "",
    link: o.link ?? "",
    until: o.until ?? 0,
    invited: !!o.invited,
    validated: !!o.validated,
    daysUsed: o.daysUsed ?? 0,
    pending: o.pending ?? 0,
    ok: o.ok ?? 0,
    earned: o.earned ?? 0,
    capDays: o.capDays ?? 365,
    inviteeDays: o.inviteeDays ?? 7,
    referrerDays: o.referrerDays ?? 5,
    welcomeDays: o.welcomeDays ?? 3,
    programme: o.programme ?? true,
    canEnterCode: !!o.canEnterCode,
    terms: o.terms ?? "",
    needDays: o.needDays ?? 3,
    needNetworks: o.needNetworks ?? 1,
    friends: (o.friends ?? []).map((f: any) => ({ days: f.days ?? 0, counted: !!f.counted })),
  };
}

const entries = (a: any[] | undefined): BoardEntry[] => (a ?? []).map((e) => ({ rank: e.rank ?? 0, name: e.name ?? "", n: e.n ?? 0, me: !!e.me }));

function boardOf(o: any): Board {
  const m = o.me;
  return {
    month: o.month ?? "",
    winners: o.winners ?? 0,
    bonusDays: o.bonusDays ?? 0,
    topMonth: entries(o.topMonth),
    topAll: entries(o.topAll),
    lastMonth: o.lastMonth?.month ?? "",
    lastTop: entries(o.lastMonth?.top),
    me: m
      ? {
          name: m.name ?? "",
          show: !!m.show,
          listed: !!m.listed,
          month: m.month ?? 0,
          all: m.all ?? 0,
          rankMonth: m.rankMonth ?? 0,
          rankAll: m.rankAll ?? 0,
          won: (m.won ?? []).map((w: any) => ({ month: w.month ?? "", place: w.place ?? 0 })),
        }
      : null,
  };
}

const KNOWN_ERRORS: [string, string][] = [
  ["this invitation code doesn't exist", tk("This invitation code doesn't exist.")],
  ["this is your own invitation code", tk("This is your own invitation code.")],
  ["this phone already used an invitation code", tk("This computer already used an invitation code.")],
  ["an invitation code can be entered during the first week only", tk("An invitation code can be entered during the first week only.")],
  ["this person was invited by you", tk("This person was invited by you.")],
  ["the referral programme has ended", tk("The referral programme has ended.")],
];

class ReferralState {
  status = $state<ReferralStatus>(statusOf("{}"));
  private device = "";

  get known() {
    return this.status.code !== "";
  }

  private async dev(): Promise<string> {
    if (!this.device) this.device = await shell<string>("trial_device").catch(() => "");
    return this.device;
  }

  /** The figures kept from the last answer, without asking the server. */
  async load() {
    this.status = statusOf(await api.referralStatus().catch(() => "{}"));
  }

  /** Mosaik opened: the server's daily call, with the networks connected now (the engine makes
   *  it at most once a UTC day unless forced, or when this computer's invitation may now count). */
  async opened(networks: number, force = false) {
    const before = this.status;
    const due = before.invited && !before.validated && before.daysUsed >= before.needDays && networks >= before.needNetworks;
    const device = await this.dev();
    try {
      this.status = statusOf(await api.premiumWelcome(device, Math.max(0, networks), force || due));
    } catch {
      await this.load();
    }
  }

  /** An invitation code typed here. */
  async enter(code: string, ticket = ""): Promise<{ ok: true } | { page: string } | { error: string }> {
    const clean = code.toUpperCase().replace(/[^A-Z0-9]/g, "");
    if (clean.length < 4) return { error: t("This invitation code doesn't exist.") };
    try {
      const o = parse<any>(await api.referralInvite(await this.dev(), clean, ticket), {});
      if (o?.page) return { page: o.page };
      this.status = statusOf(JSON.stringify(o));
      return { ok: true };
    } catch (e) {
      const msg = String(e);
      const known = KNOWN_ERRORS.find(([k]) => msg.includes(k));
      return { error: known ? t(known[1]) : t("Couldn't reach Mosaik's server. Check your connection and try again.") };
    }
  }

  /** The invitation message, ready to paste anywhere. */
  message(): string {
    const s = this.status;
    return t(
      "Free Premium on Mosaik! All your chats (WhatsApp, Instagram, Messenger, Telegram…) in one app. Install it with my link and get up to %1 days of Premium for free: %2",
      String(s.welcomeDays + s.inviteeDays),
      s.link,
    );
  }

  private async server(path: string, body: any): Promise<any> {
    try {
      return parse<any>(await api.premiumRequest(path, JSON.stringify(body)), {});
    } catch (e) {
      const err = String(e);
      throw new Error(
        err.includes("name can't be used")
          ? t("This name can't be used: 2 to 20 letters or digits, no links.")
          : err.includes("choose a name")
            ? t("Choose a name to appear on the leaderboard.")
            : err.includes("too many")
              ? t("Too many tries today. Try again tomorrow.")
              : err.includes("programme has ended")
                ? t("The referral programme has ended.")
                : t("Couldn't reach Mosaik's server. Check your connection and try again."),
      );
    }
  }

  /** The best inviters and this computer's place. */
  async board(): Promise<Board> {
    return boardOf(await this.server("/leaderboard", { device: await this.dev() }));
  }

  /** Whether this computer appears on the leaderboard, and under which name. */
  async setBoard(show: boolean, name: string): Promise<Board> {
    return boardOf(await this.server("/leaderboard/me", { device: await this.dev(), show, name: name.trim() }));
  }

  /** The name as the server will take it, checked here first (2 to 20 letters, no links). */
  nameOk(name: string): boolean {
    const n = name.trim();
    const len = [...n].length;
    if (len < 2 || len > 20) return false;
    if (!/^[\p{L}\p{N}]/u.test(n) || /[^\p{L}\p{N} _'-]/u.test(n)) return false;
    const flat = n.toLowerCase().replace(/[^\p{L}\p{N}]/gu, "");
    return !["http", "www", "mosaik", "admin", "support", "moderat", "official", "staff"].some((w) => flat.includes(w));
  }
}

export const referral = new ReferralState();
