import { DurableObject } from "cloudflare:workers"
import { onLicence } from "./seats.js"
import { langOf } from "./pages.js"

// The welcome Premium and the referral programme.
//
// Every new phone gets WELCOME_DAYS of Premium the first time the app starts. Each phone also
// has its own invitation code, shared as ORIGIN/r/<CODE>. A friend who installs Mosaik with it
// (the page's "Open with my invitation" button, or the code typed on the app's welcome screen)
// is a pending referral; it is validated once that phone has connected a network and opened
// the app on 3 different days. Then the friend gets REF_INVITEE_DAYS and the referrer
// REF_REFERRER_DAYS. Days earned in advance are capped at REF_CAP_DAYS per person: past it, a
// referral brings nothing until the stock goes down. A referrer who pays a subscription gets the
// days on Stripe instead: the next charge moves back (trial_end, no proration).
//
// A phone is told apart by the hash of its Android ID the app sends (the same one as the trial
// codes: kept across reinstalls), hashed again here. Nothing else is kept: no address, no
// fingerprint, no name. The state lives in one SQLite-backed Durable Object ("Referrals"), not in
// KV: increments are atomic (two friends validated at the same time both count) and KV's free
// quota of 1,000 writes a day stays for the licences. The object is written only on rare events:
// a new phone, an invitation, one of the first 3 days of use, a validation, a reward. The app
// asks at most once a day; a day already counted is a read only. Counts for the dashboard also
// go to Analytics Engine.
//
// Settings (wrangler.toml vars, all optional):
//   WELCOME_DAYS        Premium days for a new phone (default 3; 0 = no welcome gift)
//   REFERRALS           "off" stops new invitations and rewards (days already given stay)
//   REF_INVITEE_DAYS    days for a validated friend (default 7)
//   REF_REFERRER_DAYS   days for the referrer per validated friend (default 5)
//   REF_CAP_DAYS        the most days earned in advance per person (default 365)
//   REF_BLOCK           comma-separated codes that earn nothing (abuse)
//   STRIPE_API          Stripe's address (tests point it at a stand-in)
//   TURNSTILE_SITEKEY   with the secret TURNSTILE_SECRET: an invitation needs a ticket from the
//                       invitation page, given after Cloudflare Turnstile's check that a person
//                       is there (see "Against made-up friends" below)
//   TURNSTILE_API       Turnstile's address (tests)
//   REF_MONTH_MAX       the most friends a referrer is rewarded for in 30 days (default 6; 0: no
//                       limit); past it a validated friend still gets its days, the referrer none
//   NEW_PHONES_PER_IP   new phones (welcome rows) one connection may create a day (default 20)
//   BOARD_SIZE          how many referrers the leaderboard lists (default 10, at most 50)
//   BOARD_PER_IP        leaderboard reads one connection may make a day (default 200)
//   BOARD_NAMES_PER_IP  leaderboard name changes one connection may make a day (default 20)
//
// The leaderboard (POST /leaderboard, /leaderboard/me). Referrers ranked by friends counted, this
// calendar month (UTC) and all time. Each one is shown under the name they chose, or as "Mosaik
// user #1234" (a number derived from their code with a secret: it can't be turned back into the
// code, the device or anything else); anyone can leave it. Nothing else about a referrer is
// returned: no code, no device, no install, no date. The lists are kept 5 minutes in the object.
//
// Against made-up friends. Mosaik's code is public, so nothing here relies on the app keeping a
// secret: every rule is checked on this server. A friend counts once per Android ID hash, after
// 3 different days seen here (the server counts them, the app can't say it), with at least one
// network, never for its own code nor for a mutual pair, within the first week, under the cap.
// What a script can still do is invent Android ID hashes. With Turnstile on, each invitation
// also needs a single-use ticket that the invitation page gives only after Turnstile's check,
// signed with a key derived from the server's own secret: a script then needs a person (or a
// solved challenge) per made-up friend. REF_BLOCK cuts off a code that abuses anyway.

const DAY = 86400e3
const SHARE_IDLE = 30 * DAY // a device that hasn't asked for so long frees its place
const INVITE_WINDOW = 7 * DAY // a code can be entered during the first week only
export const VALID_DAYS = 3 // different days of use before a referral counts
const CODE_ALPHABET = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789"

function num(v, dflt) {
  const n = parseInt(v ?? "", 10)
  return Number.isFinite(n) && n >= 0 ? n : dflt
}

// Keep the actual start and end configured after Christmas. The interval also
// protects unused days on phones that never connected during the offer.
function christmas(env, now) {
  const start = Date.parse(env.CHRISTMAS_START)
  const end = Date.parse(env.CHRISTMAS_END || "2026-12-24T23:00:00Z")
  return { start, end, active: env.CHRISTMAS === "on" && start <= now && now < end }
}

// Only credit() materializes elapsed pause time. No daily writes or table scan.
function giftUntil(row, env, now) {
  const { start, end } = christmas(env, now)
  const from = Math.max(start, row.created, row.credited_at || 0)
  return row.until > from && end > from ? row.until + Math.max(0, Math.min(now, end) - from) : row.until
}

async function gift(env, h, row, install, now, capable) {
  const { active, end } = christmas(env, now)
  const until = giftUntil(row, env, now)
  if (!active && until <= now) return {}
  const e = Math.floor((active ? end : Math.min(until, now + 14 * DAY)) / 1000)
  // Older apps silence analytics for every privacy plan, even a temporary gift.
  const p = active && capable === true ? "privacy_christmas" : "premium_gift"
  const token = await h.sign(env, { v: 1, k: "GIFT", p, d: await h.hash(install), e, i: Math.floor(now / 1000) })
  return { token, expires: e }
}

export function referralSettings(env) {
  return {
    welcome: Math.min(num(env.WELCOME_DAYS, 3), 31),
    on: String(env.REFERRALS || "on").toLowerCase() !== "off",
    invitee: Math.min(num(env.REF_INVITEE_DAYS, 7), 90),
    referrer: Math.min(num(env.REF_REFERRER_DAYS, 5), 90),
    cap: Math.min(num(env.REF_CAP_DAYS, 365), 700),
    blocked: new Set(String(env.REF_BLOCK || "").split(",").map(s => s.trim().toUpperCase()).filter(Boolean)),
    monthMax: num(env.REF_MONTH_MAX, 6),
    newPerIp: num(env.NEW_PHONES_PER_IP, 20),
    // The monthly bonus: the best referrers of each month get days of Premium.
    topWinners: Math.min(num(env.REF_MONTH_WINNERS, 3), 10),
    topDays: Math.min(num(env.REF_MONTH_BONUS_DAYS, 30), 90),
  }
}

/** A code as typed or pasted: upper case, letters and digits only. */
export function normCode(c) {
  return String(c || "").toUpperCase().replace(/[^A-Z0-9]/g, "").slice(0, 16)
}

const utcDay = ms => new Date(ms).toISOString().slice(0, 10)
/** The first instant (ms) of `ms`'s calendar month, UTC. */
const monthStart = ms => { const d = new Date(ms); return Date.UTC(d.getUTCFullYear(), d.getUTCMonth(), 1) }
/** The first instant (ms) of the month after `ms`'s, UTC. */
const nextMonth = ms => { const d = new Date(ms); return Date.UTC(d.getUTCFullYear(), d.getUTCMonth() + 1, 1) }
/** "2027-06" for an instant of June 2027 (UTC). */
const monthKey = ms => new Date(ms).toISOString().slice(0, 7)
const BOARD_CACHE = 5 * 60e3

// ---- The Durable Object: one instance ("all"), SQLite ----

export class Referrals extends DurableObject {
  constructor(ctx, env) {
    super(ctx, env)
    this.sql = ctx.storage.sql
    this.sql.exec(`CREATE TABLE IF NOT EXISTS phone(
      dev TEXT PRIMARY KEY,          -- hash of the app's hashed Android ID
      code TEXT NOT NULL UNIQUE,     -- this phone's own invitation code
      created INTEGER NOT NULL,      -- ms, first start seen
      until INTEGER NOT NULL,        -- ms, end of the Premium given here (welcome + rewards)
      days INTEGER NOT NULL DEFAULT 1, -- different days of use seen, counted up to 3
      last_day TEXT NOT NULL,        -- the last of them (UTC date)
      by TEXT,                       -- the code this phone was invited with
      validated INTEGER,             -- ms, when this phone's referral counted
      lic TEXT,                      -- this phone's paid licence key, if any (rewards go to Stripe)
      paid_end INTEGER,              -- s, the paid period's end before days were added on Stripe
      pending INTEGER NOT NULL DEFAULT 0, -- friends invited, not validated yet
      ok INTEGER NOT NULL DEFAULT 0,  -- friends validated
      earned INTEGER NOT NULL DEFAULT 0, -- days earned (as a friend and as a referrer)
      capped INTEGER NOT NULL DEFAULT 0  -- days not given because of the cap
    )`)
    this.sql.exec("CREATE INDEX IF NOT EXISTS phone_by ON phone(by)")
    // Invitation tickets already used (until they expire anyway).
    this.sql.exec("CREATE TABLE IF NOT EXISTS ticket(id TEXT PRIMARY KEY, exp INTEGER NOT NULL)")
    // Daily counters against floods (see allow()): a kind and who (a keyed hash of the address,
    // or the app's report ID), today's count. Rows of past days are deleted.
    this.sql.exec("CREATE TABLE IF NOT EXISTS hit(k TEXT PRIMARY KEY, n INTEGER NOT NULL, day TEXT NOT NULL)")
    this.sql.exec("CREATE INDEX IF NOT EXISTS hit_day ON hit(day)")
    // The leaderboard's choices, added after the first version: the name the phone chose and
    // whether it is shown (opt-in: hidden until the phone asks).
    const cols = new Set(this.sql.exec("PRAGMA table_info(phone)").toArray().map(c => c.name))
    if (!cols.has("credited_at")) this.sql.exec("ALTER TABLE phone ADD COLUMN credited_at INTEGER")
    if (!cols.has("board_name")) this.sql.exec("ALTER TABLE phone ADD COLUMN board_name TEXT")
    if (!cols.has("board_show")) this.sql.exec("ALTER TABLE phone ADD COLUMN board_show INTEGER NOT NULL DEFAULT 0")
    this.sql.exec("CREATE INDEX IF NOT EXISTS phone_validated ON phone(validated)")
    // The monthly bonus: the winners of each month (YYYY-MM), written once, and whether each one
    // was given its days (taken once, see takeWin()).
    this.sql.exec(`CREATE TABLE IF NOT EXISTS win(month TEXT NOT NULL, code TEXT NOT NULL, place INTEGER NOT NULL,
      n INTEGER NOT NULL, paid INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(month, code))`)
    this.sql.exec("CREATE TABLE IF NOT EXISTS win_month(month TEXT PRIMARY KEY, at INTEGER NOT NULL)")
    // The installs seen with each phone (a hash of the install ID): the welcome days are given
    // once per install too, not only once per Android ID hash. The token is bound to the
    // install, so a script that invents a new Android ID hash at each call, with the install of
    // a real app, gets that phone's row back instead of a new welcome.
    this.sql.exec("CREATE TABLE IF NOT EXISTS inst(ih TEXT PRIMARY KEY, dev TEXT NOT NULL)")
    // The other devices a phone's given Premium is shared with (its paired computers, see
    // shareGift): a hash of each one's install and when it last asked.
    this.sql.exec("CREATE TABLE IF NOT EXISTS share(dev TEXT NOT NULL, ih TEXT NOT NULL, at INTEGER NOT NULL, PRIMARY KEY(dev, ih))")
    this.sql.exec("CREATE INDEX IF NOT EXISTS share_ih ON share(ih)")
  }

  /** Counts one more use of `k` today; false (and nothing counted) once `max` were seen. */
  count(k, max, now) {
    const day = utcDay(now)
    if (this.swept !== day) { this.sql.exec("DELETE FROM hit WHERE day < ?", day); this.swept = day }
    const r = this.one("SELECT n, day FROM hit WHERE k=?", k)
    const n = r && r.day === day ? r.n : 0
    if (n >= max) return false
    this.sql.exec("INSERT INTO hit(k, n, day) VALUES (?,?,?) ON CONFLICT(k) DO UPDATE SET n=excluded.n, day=excluded.day", k, n + 1, day)
    return true
  }

  async hit(k, max, now) {
    return this.count(k, max, now)
  }

  one(q, ...args) {
    return this.sql.exec(q, ...args).toArray()[0] || null
  }

  byDev(dev) { return this.one("SELECT * FROM phone WHERE dev=?", dev) }
  byCode(code) { return this.one("SELECT * FROM phone WHERE code=?", code) }

  newCode() {
    for (;;) {
      const r = crypto.getRandomValues(new Uint8Array(8))
      const code = Array.from(r, b => CODE_ALPHABET[b % 32]).join("")
      if (!this.byCode(code)) return code
    }
  }

  /** The phone's row, created on its first start with the welcome days. Counts one more day of
   *  use while fewer than 3 were seen. `created` tells a new phone. */
  async start(dev, now, welcomeDays, from = "", maxNew = 0, ih = "") {
    let row = this.byDev(dev)
    // An install already seen with another phone: that phone (see the inst table).
    const seen = ih ? this.one("SELECT dev FROM inst WHERE ih=?", ih) : null
    if (!row && seen) row = this.byDev(seen.dev)
    if (!row) {
      // Made-up Android ID hashes from one connection: a few new phones a day, not thousands.
      if (from && maxNew > 0 && !this.count(`phone:${from}`, maxNew, now)) throw new Error("too many new phones")
      const code = this.newCode()
      this.ctx.storage.transactionSync(() => {
        this.sql.exec("INSERT INTO phone(dev, code, created, until, last_day) VALUES (?,?,?,?,?)", dev, code, now, now + welcomeDays * DAY, utcDay(now))
        if (ih) this.sql.exec("INSERT OR REPLACE INTO inst(ih, dev) VALUES (?,?)", ih, dev)
      })
      return { row: this.byDev(dev), created: true }
    }
    if (ih && !seen) this.sql.exec("INSERT OR IGNORE INTO inst(ih, dev) VALUES (?,?)", ih, row.dev)
    const today = utcDay(now)
    if (row.days < VALID_DAYS && today > row.last_day) {
      this.sql.exec("UPDATE phone SET days=days+1, last_day=? WHERE dev=?", today, row.dev)
      row = this.byDev(row.dev)
    }
    return { row, created: false }
  }

  /** Takes a ticket once: false when it was used already. */
  /** Shares the phone's given Premium with another device (install hash `toIh`): only when the
   *  asking install (`giverIh`) was seen with that phone, with at most `max` devices, one silent
   *  for SHARE_IDLE making room for a new one. A device takes it from one phone at a time.
   *  Returns the phone's row. */
  async share(dev, giverIh, toIh, now, max) {
    const row = this.byDev(dev)
    const giver = this.one("SELECT dev FROM inst WHERE ih=?", giverIh)
    if (!row || !giver || giver.dev !== dev) throw new Error("unknown phone")
    const known = this.one("SELECT at FROM share WHERE dev=? AND ih=?", dev, toIh)
    if (known) {
      // Written once a day at most (the computer asks every few hours).
      if (now - known.at > DAY) this.sql.exec("UPDATE share SET at=? WHERE dev=? AND ih=?", now, dev, toIh)
      return row
    }
    const list = this.sql.exec("SELECT ih, at FROM share WHERE dev=? ORDER BY at", dev).toArray()
    if (list.length >= max && list[0].at > now - SHARE_IDLE) throw new Error("too many devices")
    this.ctx.storage.transactionSync(() => {
      if (list.length >= max) this.sql.exec("DELETE FROM share WHERE dev=? AND ih=?", dev, list[0].ih)
      this.sql.exec("DELETE FROM share WHERE ih=?", toIh)
      this.sql.exec("INSERT INTO share(dev, ih, at) VALUES (?,?,?)", dev, toIh, now)
    })
    return row
  }

  async useTicket(id, exp, now) {
    this.sql.exec("DELETE FROM ticket WHERE exp < ?", now)
    if (this.one("SELECT id FROM ticket WHERE id=?", id)) return false
    this.sql.exec("INSERT INTO ticket(id, exp) VALUES (?,?)", id, exp)
    return true
  }

  /** The paid licence a phone holds (checked by the Worker), for rewards on Stripe. */
  async setLicence(dev, key) {
    this.sql.exec("UPDATE phone SET lic=? WHERE dev=?", key || null, dev)
  }

  /** Records that `dev` was invited with `code`. Throws a reason when it can't be. */
  async invite(dev, code, now) {
    const row = this.byDev(dev)
    if (!row) throw new Error("unknown phone")
    if (row.by) {
      if (row.by === code) return row
      throw new Error("already invited")
    }
    if (row.code === code) throw new Error("own code")
    if (now - row.created > INVITE_WINDOW) throw new Error("too late")
    const ref = this.byCode(code)
    if (!ref) throw new Error("unknown code")
    // Two phones inviting each other would both earn for nothing.
    if (ref.by === row.code) throw new Error("mutual")
    this.ctx.storage.transactionSync(() => {
      this.sql.exec("UPDATE phone SET by=? WHERE dev=?", code, dev)
      this.sql.exec("UPDATE phone SET pending=pending+1 WHERE code=?", code)
    })
    return this.byDev(dev)
  }

  /** Validates `dev`'s referral when it is due. Returns the two rows, or null when nothing
   *  happened. Done once: `validated` is set in the same transaction. */
  async validate(dev, now) {
    const row = this.byDev(dev)
    if (!row || !row.by || row.validated || row.days < VALID_DAYS) return null
    const ref = this.byCode(row.by)
    if (!ref) return null
    this.ctx.storage.transactionSync(() => {
      this.sql.exec("UPDATE phone SET validated=? WHERE dev=?", now, dev)
      this.sql.exec("UPDATE phone SET pending=MAX(pending-1, 0), ok=ok+1 WHERE code=?", row.by)
    })
    return { friend: this.byDev(dev), referrer: this.byCode(row.by) }
  }

  /** Friends of `code` validated since `since` (ms), the one just validated included. */
  async validatedSince(code, since) {
    return this.one("SELECT COUNT(*) AS n FROM phone WHERE by=? AND validated > ?", code, since)?.n || 0
  }

  /** Days a referrer was not given (the monthly limit): counted as capped. */
  async refused(code, days) {
    this.sql.exec("UPDATE phone SET capped=capped+? WHERE code=?", days, code)
  }

  /** Adds up to `days` of Premium on this phone's own gift, within the cap. Returns the days given. */
  async credit(code, days, capDays, now) {
    const row = this.byCode(code)
    if (!row || days <= 0) return 0
    const stock = Math.max(0, giftUntil(row, this.env, now) - now)
    const room = Math.max(0, Math.floor((capDays * DAY - stock) / DAY))
    const given = Math.min(days, room)
    this.sql.exec("UPDATE phone SET until=?, credited_at=?, earned=earned+?, capped=capped+? WHERE code=?",
      now + stock + given * DAY, now, given, days - given, code)
    return given
  }

  /** Days given on Stripe instead (the Worker moved the subscription's next charge). */
  async creditedOnStripe(code, given, refused, paidEnd) {
    this.sql.exec("UPDATE phone SET earned=earned+?, capped=capped+?, paid_end=? WHERE code=?", given, refused, paidEnd, code)
  }

  /** The friends invited with `code`, newest first: how far each is (days of use, counted), no
   *  more. They are told apart by their order only. */
  async friendsOf(code, max = 30) {
    return this.sql.exec("SELECT days, validated FROM phone WHERE by=? ORDER BY created DESC LIMIT ?", code, max)
      .toArray().map(r => ({ days: Math.min(r.days, VALID_DAYS), counted: !!r.validated }))
  }

  /** The referrers of the month starting at `from` (ms, UTC) and ending at `to`, best first:
   *  most friends counted, then who got there first (the time of their last friend counted). */
  monthRows(from, to, limit) {
    return this.sql.exec(`SELECT p.code AS code, p.board_name AS name, p.board_show AS show, COUNT(*) AS n,
      MAX(f.validated) AS reached FROM phone f JOIN phone p ON p.code = f.by
      WHERE f.validated >= ? AND f.validated < ? GROUP BY p.code ORDER BY n DESC, reached ASC LIMIT ?`, from, to, limit).toArray()
  }

  /** The leaderboard's two lists (kept BOARD_CACHE ms): codes inside, never returned as such.
   *  Everyone is ranked (the monthly bonus doesn't depend on being shown); a phone that didn't
   *  choose to be shown is in the list without its name. */
  boardLists(now, size, blocked) {
    const month = monthStart(now)
    const c = this.boardCache
    if (c && c.month === month && c.size === size && now - c.at < BOARD_CACHE && now >= c.at) return c
    const keep = rows => rows.filter(r => !blocked.has(r.code)).slice(0, size)
    const extra = size + blocked.size
    const all = keep(this.sql.exec(`SELECT code, board_name AS name, board_show AS show, ok AS n FROM phone
      WHERE ok > 0 ORDER BY ok DESC, created ASC LIMIT ?`, extra).toArray())
    const mon = keep(this.monthRows(month, nextMonth(month), extra))
    this.boardCache = { month, size, at: now, all, mon }
    return this.boardCache
  }

  /** The leaderboard, with the asking phone's own place when it is known. */
  async board(dev, now, size, blockedList, wins = 3) {
    const blocked = new Set(blockedList)
    const lists = this.boardLists(now, size, blocked)
    const row = dev ? this.byDev(dev) : null
    // Last month's winners, as they were written (see monthWinners()).
    const prev = monthKey(monthStart(lists.month - 1))
    const last = this.sql.exec(`SELECT w.place AS place, w.n AS n, w.code AS code, p.board_name AS name, p.board_show AS show
      FROM win w JOIN phone p ON p.code = w.code WHERE w.month=? ORDER BY w.place LIMIT ?`, prev, wins).toArray()
    let me = null
    if (row) {
      const month = lists.month
      const out = JSON.stringify([...blocked, row.code])
      const mine = this.one(`SELECT COUNT(*) AS n, MAX(validated) AS reached FROM phone WHERE by=? AND validated >= ?`, row.code, month)
      const n = mine?.n || 0
      // Places: 1 + those ahead. All time, ties share a place; this month, who got there first
      // is ahead (the bonus's rule).
      const aheadAll = row.ok > 0 ? this.one(`SELECT COUNT(*) AS n FROM phone WHERE ok > ?
        AND code NOT IN (SELECT value FROM json_each(?))`, row.ok, out).n : 0
      const aheadMon = n > 0 ? this.one(`SELECT COUNT(*) AS n FROM (SELECT f.by AS code, COUNT(*) AS c, MAX(f.validated) AS r
        FROM phone f WHERE f.validated >= ? AND f.by NOT IN (SELECT value FROM json_each(?)) GROUP BY f.by)
        WHERE c > ? OR (c = ? AND r < ?)`, month, out, n, n, mine.reached).n : 0
      const won = this.sql.exec("SELECT month, place FROM win WHERE code=? ORDER BY month DESC LIMIT 12", row.code).toArray()
      me = {
        code: row.code, name: row.board_name || "", show: !!row.board_show, blocked: blocked.has(row.code),
        all: row.ok, month: n,
        rankAll: row.ok > 0 ? aheadAll + 1 : 0, rankMonth: n > 0 ? aheadMon + 1 : 0,
        won: won.map(w => ({ month: w.month, place: w.place })),
      }
    }
    return { month: lists.month, all: lists.all, mon: lists.mon, last, prev, me }
  }

  /** The phone's choices for the leaderboard. False when the phone is unknown. */
  async setBoard(dev, name, show) {
    const row = this.byDev(dev)
    if (!row) return false
    this.sql.exec("UPDATE phone SET board_name=?, board_show=? WHERE dev=?", name || null, show ? 1 : 0, dev)
    this.boardCache = null
    return true
  }

  /** The winners of `month` (YYYY-MM, ended), written the first time only: the same list
   *  however many times it is asked. Each one with whether it was given its days already. */
  async monthWinners(month, count, blockedList) {
    if (!this.one("SELECT month FROM win_month WHERE month=?", month)) {
      const from = Date.parse(`${month}-01T00:00:00Z`)
      const blocked = new Set(blockedList)
      const rows = this.monthRows(from, nextMonth(from), count + blocked.size)
        .filter(r => !blocked.has(r.code) && r.n >= 1).slice(0, count)
      this.ctx.storage.transactionSync(() => {
        rows.forEach((r, i) => this.sql.exec("INSERT INTO win(month, code, place, n) VALUES (?,?,?,?)", month, r.code, i + 1, r.n))
        this.sql.exec("INSERT INTO win_month(month, at) VALUES (?,?)", month, Date.now())
      })
      this.boardCache = null
    }
    return this.sql.exec("SELECT code, place, n, paid FROM win WHERE month=? ORDER BY place", month).toArray()
  }

  /** Marks a winner as given its days: true once only (a second run gives nothing). */
  async takeWin(month, code) {
    const r = this.one("SELECT paid FROM win WHERE month=? AND code=?", month, code)
    if (!r || r.paid) return false
    this.sql.exec("UPDATE win SET paid=1 WHERE month=? AND code=?", month, code)
    return true
  }

  /** The figures for /admin. */
  async stats(now) {
    const { start, end, active } = christmas(this.env, now)
    // Match giftUntil for the dashboard, including phones still offline.
    const pausedUntil = Math.min(end, now)
    const totals = this.one(`SELECT COUNT(*) AS phones, COUNT(by) AS invited, COUNT(validated) AS validated,
      COALESCE(SUM(earned),0) AS earnedDays, COALESCE(SUM(capped),0) AS cappedDays,
      COALESCE(SUM(? OR until > ? - MAX(0, ? - MAX(created, ?, COALESCE(credited_at, 0)))),0) AS giftActive, COALESCE(SUM(ok > 0),0) AS referrers,
      COALESCE(SUM(lic IS NOT NULL),0) AS paying FROM phone`,
      Number(active), now, pausedUntil || 0, start || now)
    const top = this.sql.exec(`SELECT code, ok, pending, earned, capped, lic IS NOT NULL AS paying FROM phone
      WHERE ok > 0 OR pending > 0 ORDER BY ok DESC, pending DESC LIMIT 25`).toArray()
    const since = now - 30 * DAY
    const perDay = {}
    for (const r of this.sql.exec("SELECT date(created/1000,'unixepoch') AS d, COUNT(*) AS n, COUNT(by) AS i FROM phone WHERE created > ? GROUP BY d", since)) {
      perDay[r.d] = { ...(perDay[r.d] || {}), phones: r.n, invited: r.i }
    }
    for (const r of this.sql.exec("SELECT date(validated/1000,'unixepoch') AS d, COUNT(*) AS n FROM phone WHERE validated > ? GROUP BY d", since)) {
      perDay[r.d] = { ...(perDay[r.d] || {}), validated: r.n }
    }
    return { totals, top, perDay }
  }
}

// ---- The Worker's side: the routes ----

/** The one Referrals object. */
function store(env) {
  return env.REFERRALS_DO.get(env.REFERRALS_DO.idFromName("all"))
}

/**
 * POST /welcome {install, device, key?, networks?, ref?}: the app's daily call. Creates the
 * phone's row on its first start (the welcome days), counts its days of use, takes an invitation
 * code it brings, validates its referral when due, and returns the status and a token for the
 * Premium given here (when some is left).
 */
export async function welcome(req, env, h) {
  const b = await h.body(req)
  h.checkInstall(b.install)
  const s = referralSettings(env)
  const now = h.now(req)
  const st = store(env)
  const { row: first, created } = await start(env, req, h, st, await devId(b.device, h), now, s, b.install)
  // The phone's row: the one of this install when it was seen with another Android ID hash.
  const dev = first.dev
  let row = first
  if (created) point(env, "ref_welcome", s.welcome ? "gift" : "none", b)
  // A paid licence on this phone: its rewards go to its subscription.
  if (b.key && b.key !== row.lic) {
    const key = await paidLicence(env, h, b.key, b.install)
    if (key && key !== row.lic) { await st.setLicence(dev, key); row = { ...row, lic: key } }
  }
  if (b.ref && !row.by && s.on && await ticketOk(env, h, st, normCode(b.ref), b.ticket, now)) {
    try { row = await st.invite(dev, normCode(b.ref), now); point(env, "ref_invite", "link", b) } catch {}
  }
  if (s.on && row.by && !row.validated && row.days >= VALID_DAYS && (parseInt(b.networks, 10) || 0) >= 1) {
    const v = await st.validate(dev, now)
    if (v) {
      point(env, "ref_validated", "", b)
      if (!s.blocked.has(v.friend.code)) await reward(env, h, st, v.friend, s.invitee, s.cap, now, b)
      // REF_MONTH_MAX: a referrer is rewarded for so many friends in 30 days, no more (made-up
      // friends would otherwise keep one phone at the cap for ever).
      const over = s.monthMax > 0 && await st.validatedSince(v.referrer.code, now - 30 * DAY) > s.monthMax
      if (over) await st.refused(v.referrer.code, s.referrer)
      else if (!s.blocked.has(v.referrer.code)) await reward(env, h, st, v.referrer, s.referrer, s.cap, now, b)
      row = await st.byDev(dev)
    }
  }
  return h.json(await status(env, h, st, row, b, now, s))
}

/**
 * POST /welcome/share {install, device, to}: the Premium given to this phone (welcome days and
 * rewards), for another device of its owner: the paired computer, install `to`, which asks the
 * phone over their link (engine_link.rs, link_premium). Returns a token bound to `to`, ending
 * with the phone's days (and renewed the same way, every few hours while they are paired), or {}
 * when none are left. Against sharing with everyone: the asking install must be one seen with
 * that phone, the days are shared with SHARE_MAX devices (default 2), a device silent for 30
 * days makes room, a device takes them from one phone at a time, and SHARES_PER_IP a day per
 * connection (default 50). The days themselves never grow.
 */
export async function shareGift(req, env, h) {
  const b = await h.body(req)
  h.checkInstall(b.install)
  h.checkInstall(b.to)
  if (b.to === b.install) throw new h.Problem("a device shares with another one")
  const now = h.now(req)
  if (!await allow(env, `share:ip:${await addressKey(env, req, now)}`, num(env.SHARES_PER_IP, 50), now)) {
    throw new h.Problem("too many requests from this connection today, try again tomorrow", 429)
  }
  const dev = await devId(b.device, h)
  let row
  try {
    row = await store(env).share(dev, await h.hash(`refinst:${b.install}`), await h.hash(`refinst:${b.to}`), now, Math.max(1, num(env.SHARE_MAX, 2)))
  } catch (e) {
    const m = String(e && e.message || e)
    if (/too many devices/.test(m)) throw new h.Problem("this Premium is already shared with the most devices: one not used for 30 days makes room", 429)
    if (/unknown phone/.test(m)) throw new h.Problem("unknown phone", 404)
    throw e
  }
  const result = await gift(env, h, row, b.to, now, b.christmasPrivacy)
  if (result.token) point(env, "ref_share", "", b)
  return h.json(result)
}

/** POST /invite {install, device, code}: the code typed on the welcome screen. */
export async function invite(req, env, h) {
  const b = await h.body(req)
  h.checkInstall(b.install)
  const dev = await devId(b.device, h)
  const s = referralSettings(env)
  if (!s.on) throw new h.Problem("the referral programme has ended", 410)
  const now = h.now(req)
  const st = store(env)
  const code = normCode(b.code)
  if (code.length < 4) throw new h.Problem("this invitation code doesn't exist", 404)
  const { row: before } = await start(env, req, h, st, dev, now, s, b.install)
  // With Turnstile on, the invitation page gives the ticket: the app opens it.
  if (!before.by && !await ticketOk(env, h, st, code, b.ticket, now)) {
    return h.json({ error: "open the invitation page to confirm", page: `${env.ORIGIN}/r/${code}` }, 428)
  }
  let row
  try {
    row = await st.invite(before.dev, code, now)
  } catch (e) {
    const m = String(e.message || e)
    const why = {
      "unknown code": ["this invitation code doesn't exist", 404],
      "own code": ["this is your own invitation code", 409],
      "already invited": ["this phone already used an invitation code", 409],
      "too late": ["an invitation code can be entered during the first week only", 410],
      "mutual": ["this person was invited by you", 409],
    }[m] || ["this invitation code can't be used", 400]
    throw new h.Problem(why[0], why[1])
  }
  point(env, "ref_invite", "code", b)
  return h.json(await status(env, h, st, row, b, now, s))
}

// ---- The leaderboard ----

/** A name for the leaderboard as typed: "" for none. Throws a reason when it can't be used:
 *  2 to 20 letters, digits, spaces, ' _ -; nothing that reads as a link or as Mosaik itself. */
export function boardName(raw) {
  const n = String(raw ?? "").normalize("NFKC").replace(/\s+/g, " ").trim()
  if (!n) return ""
  const len = [...n].length
  if (len < 2 || len > 20) throw new Error("length")
  if (!/^[\p{L}\p{N}][\p{L}\p{N}\p{M} _'-]*$/u.test(n)) throw new Error("characters")
  const flat = n.toLowerCase().normalize("NFKD").replace(/[^a-z0-9]/g, "")
  if (/https?|www|mosaik|admin|support|moderat|official|staff/.test(flat)) throw new Error("reserved")
  return n
}

/** A list as the app shows it: place, the name when the referrer chose to be shown ("" when
 *  not), friends counted. `shared`: ties share a place (all time); else the order decides. */
function boardRows(rows, myCode, shared) {
  const out = []
  for (let i = 0; i < rows.length; i++) {
    const r = rows[i]
    const rank = shared && i > 0 && r.n === rows[i - 1].n ? out[i - 1].rank : i + 1
    out.push({ rank, name: r.show ? r.name || "" : "", n: r.n, me: r.code === myCode })
  }
  return out
}

async function boardAnswer(env, st, dev, now, s) {
  const size = Math.min(Math.max(num(env.BOARD_SIZE, 10), 1), 50)
  const b = await st.board(dev, now, size, [...s.blocked], s.topWinners)
  const myCode = b.me?.code || ""
  const me = b.me && {
    name: b.me.name, show: b.me.show, listed: b.me.show && !!b.me.name && !b.me.blocked,
    month: b.me.month, all: b.me.all, rankMonth: b.me.rankMonth, rankAll: b.me.rankAll, won: b.me.won,
  }
  return {
    month: monthKey(b.month), size,
    // The monthly bonus, as this server gives it (0 winners: none).
    winners: s.topWinners, bonusDays: s.topDays,
    topMonth: boardRows(b.mon, myCode, false), topAll: boardRows(b.all, myCode, true),
    lastMonth: { month: b.prev, top: b.last.map(w => ({ rank: w.place, name: w.show ? w.name || "" : "", n: w.n, me: w.code === myCode })) },
    me,
  }
}

/**
 * POST /leaderboard {install, device?}: the best referrers, this month and all time, and the
 * asking phone's own place (with its device). A few hundred reads a day per connection.
 */
export async function leaderboard(req, env, h) {
  const b = await h.body(req)
  h.checkInstall(b.install)
  const s = referralSettings(env)
  if (!s.on) throw new h.Problem("the referral programme has ended", 410)
  const dev = b.device ? await devId(b.device, h) : ""
  const now = h.now(req)
  if (!await allow(env, `board:ip:${await addressKey(env, req, now)}`, num(env.BOARD_PER_IP, 200), now)) {
    throw new h.Problem("too many requests from this connection today, try again tomorrow", 429)
  }
  return h.json(await boardAnswer(env, store(env), dev, now, s))
}

/** POST /leaderboard/me {install, device, show, name}: whether to appear, and under which name.
 *  Hidden by default; appearing needs a name. */
export async function leaderboardMe(req, env, h) {
  const b = await h.body(req)
  h.checkInstall(b.install)
  const dev = await devId(b.device, h)
  const s = referralSettings(env)
  if (!s.on) throw new h.Problem("the referral programme has ended", 410)
  const now = h.now(req)
  if (!await allow(env, `boardname:ip:${await addressKey(env, req, now)}`, num(env.BOARD_NAMES_PER_IP, 20), now) ||
    !await allow(env, `boardname:${dev}`, 10, now)) {
    throw new h.Problem("too many changes today, try again tomorrow", 429)
  }
  let name
  try { name = boardName(b.name) } catch {
    throw new h.Problem("this name can't be used: 2 to 20 letters or digits, no links", 400)
  }
  const show = b.show === true
  if (show && !name) throw new h.Problem("choose a name to appear", 400)
  const st = store(env)
  if (!await st.setBoard(dev, name, show)) throw new h.Problem("unknown phone", 404)
  point(env, "ref_board", show ? "shown" : "hidden", b)
  return h.json(await boardAnswer(env, st, dev, now, s))
}

// ---- The monthly bonus ----
//
// When a calendar month (UTC) ends, its best referrers (REF_MONTH_WINNERS, default 3: most
// friends counted that month, then who got there first; at least one friend; REF_BLOCK codes
// left out) get REF_MONTH_BONUS_DAYS (default 30) of Premium, given like referral days: on the
// subscription's next charge for a paying phone, else on the gift, within REF_CAP_DAYS. Run by
// the Worker's cron on the first days of each month; the winners are written once and each is
// given its days once, so a second run (or a retry) gives nothing more. Months before
// REF_MONTH_BONUS_FROM (default 2026-12) are never paid.

/** Pays the month that ended before `now` when it wasn't yet. */
export async function monthlyBonus(env, h, now) {
  const s = referralSettings(env)
  const month = monthKey(monthStart(now) - 1)
  const from = /^\d{4}-\d{2}$/.test(env.REF_MONTH_BONUS_FROM || "") ? env.REF_MONTH_BONUS_FROM : "2026-12"
  if (!env.REFERRALS_DO || !s.on || s.topWinners < 1 || s.topDays < 1 || month < from) return { month, winners: 0, paid: 0 }
  const st = store(env)
  const wins = await st.monthWinners(month, s.topWinners, [...s.blocked])
  let paid = 0
  for (const w of wins) {
    if (w.paid || !await st.takeWin(month, w.code)) continue
    const row = await st.byCode(w.code)
    if (!row) continue
    await reward(env, h, st, row, s.topDays, s.cap, now, null)
    point(env, "ref_month_bonus", String(w.place), null, s.topDays)
    paid++
  }
  return { month, winners: wins.length, paid }
}

/** The phone's row (st.start), a new one refused past NEW_PHONES_PER_IP for this connection. */
async function start(env, req, h, st, dev, now, s, install) {
  try {
    return await st.start(dev, now, s.welcome, await addressKey(env, req, now), s.newPerIp, install ? await h.hash(`refinst:${install}`) : "")
  } catch (e) {
    if (/too many new phones/.test(String(e && e.message))) throw new h.Problem("too many new phones from this connection today, try again tomorrow", 429)
    throw e
  }
}

// ---- Daily limits against floods ----
//
// Counted in the Referrals object's SQLite (atomic, one place for the whole world), not in KV:
// KV's free plan allows 1,000 writes a day, and a flood of reports or trials must not use up the
// writes that paid licences need. A connection is counted by a hash of its address keyed with a
// secret derived from SIGNING_KEY and the day, so the stored value can't be turned back into the
// address; the rows are deleted the next day.

/** Counts one use of `k` today; false once `max` were seen (true when there is no object). */
export async function allow(env, k, max, now) {
  if (!env.REFERRALS_DO || !(max > 0)) return true
  return await store(env).hit(k, max, now)
}

/** Today's stand-in for the connection's address. */
export async function addressKey(env, req, now) {
  const ip = req.headers.get("cf-connecting-ip") || "unknown"
  const raw = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(`mosaik-limit-key:${env.SIGNING_KEY || ""}`))
  const key = await crypto.subtle.importKey("raw", raw, { name: "HMAC", hash: "SHA-256" }, false, ["sign"])
  const mac = await crypto.subtle.sign("HMAC", key, new TextEncoder().encode(`${utcDay(now)}:${ip}`))
  return Array.from(new Uint8Array(mac).slice(0, 12), x => x.toString(16).padStart(2, "0")).join("")
}

// ---- Tickets (Turnstile on) ----

const TICKET_LIFE = DAY

function turnstileOn(env) {
  return !!(env.TURNSTILE_SITEKEY && env.TURNSTILE_SECRET)
}

async function ticketKey(env) {
  const raw = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(`mosaik-invite-ticket:${env.SIGNING_KEY || ""}`))
  return crypto.subtle.importKey("raw", raw, { name: "HMAC", hash: "SHA-256" }, false, ["sign"])
}

async function ticketMac(env, code, exp, id) {
  const mac = await crypto.subtle.sign("HMAC", await ticketKey(env), new TextEncoder().encode(`${code}.${exp}.${id}`))
  return btoa(String.fromCharCode(...new Uint8Array(mac).slice(0, 18))).replace(/\+/g, "-").replace(/\//g, "_")
}

/** True when no check is asked, or `ticket` is a fresh ticket for `code` not used before. */
async function ticketOk(env, h, st, code, ticket, now) {
  if (!turnstileOn(env)) return true
  const [exp, id, mac] = String(ticket || "").split(".")
  if (!exp || !id || !mac || Number(exp) < now || !/^[A-Za-z0-9_-]{16}$/.test(id)) return false
  const want = await ticketMac(env, code, exp, id)
  if (want.length !== mac.length) return false
  let d = 0
  for (let i = 0; i < want.length; i++) d |= want.charCodeAt(i) ^ mac.charCodeAt(i)
  if (d !== 0) return false
  return await st.useTicket(id, Number(exp), now)
}

/** POST /r/<CODE>/ticket {token}: Turnstile's answer in, a ticket for the app out. */
export async function invitationTicket(url, req, env, h) {
  if (!turnstileOn(env)) throw new h.Problem("not needed", 404)
  const code = normCode(decodeURIComponent(url.pathname.slice(3, -"/ticket".length)))
  if (!/^[A-Z0-9]{8}$/.test(code)) throw new h.Problem("bad code")
  const { token } = await h.body(req)
  const form = new URLSearchParams({ secret: env.TURNSTILE_SECRET, response: String(token || "").slice(0, 4096) })
  const r = await fetch(`${env.TURNSTILE_API || "https://challenges.cloudflare.com"}/turnstile/v0/siteverify`, { method: "POST", body: form })
  const v = await r.json().catch(() => ({}))
  if (!v.success) throw new h.Problem("the check did not pass, try again", 403)
  const exp = h.now(req) + TICKET_LIFE
  const id = btoa(String.fromCharCode(...crypto.getRandomValues(new Uint8Array(12)))).replace(/\+/g, "-").replace(/\//g, "_")
  return h.json({ ticket: `${exp}.${id}.${await ticketMac(env, code, exp, id)}` })
}

async function devId(device, h) {
  if (!/^[a-f0-9]{64}$/.test(device || "")) throw new h.Problem("bad device id")
  return await h.hash(`ref:${device}`)
}

/** The licence key the app holds, when it is a running subscription with this install on it. */
async function paidLicence(env, h, raw, install) {
  let key
  try { key = h.normKey(raw) } catch { return null }
  const lic = JSON.parse((await env.LICENSES.get(`lic:${key}`)) || "null")
  if (!lic || !lic.subscription || lic.revoked) return null
  return await onLicence(env, key, lic, await h.hash(install)) ? key : null
}

/** Gives `days` to the phone of `row`: on its subscription when it pays one, else on its gift. */
async function reward(env, h, st, row, days, cap, now, b) {
  if (days <= 0) return
  if (row.lic) {
    const r = await onStripe(env, h, row, days, cap, now).catch(e => { console.log("referral: stripe", e && e.message); return null })
    if (r) {
      await st.creditedOnStripe(row.code, r.given, days - r.given, r.paidEnd)
      point(env, "ref_reward", r.given ? "stripe" : "capped", b, r.given)
      return
    }
  }
  const given = await st.credit(row.code, days, cap, now)
  point(env, "ref_reward", given ? "gift" : "capped", b, given)
}

/**
 * Moves the subscription's next charge back by up to `days` (trial_end, no proration: what was
 * paid stays paid, the days are added after it). The days earned in advance are those past the
 * paid period, capped like the gifts. Null when the licence is not a running subscription.
 */
async function onStripe(env, h, row, days, cap, now) {
  const lic = JSON.parse((await env.LICENSES.get(`lic:${row.lic}`)) || "null")
  if (!lic?.subscription || lic.revoked) return null
  // Invitations give the app's Premium only: never days of a mosaik-mcp plan (its gift instead).
  if (/^mcp_/.test(lic.plan || "")) return null
  const sub = await h.stripe(env, "GET", `/v1/subscriptions/${lic.subscription}`)
  // A cancelled subscription (or one ending) gets gift days instead.
  if (!["active", "trialing"].includes(sub.status) || sub.cancel_at_period_end || sub.cancel_at) return null
  const t = Math.floor(now / 1000)
  const end = sub.current_period_end || sub.items?.data?.[0]?.current_period_end || 0
  const base = Math.max(sub.status === "trialing" ? sub.trial_end || 0 : 0, end, t)
  // Days added before and not used yet: past the paid end kept then.
  const extended = sub.status === "trialing" && row.paid_end && base > row.paid_end
  const paidEnd = extended ? row.paid_end : base
  const stock = base - Math.max(t, paidEnd)
  const given = Math.max(0, Math.min(days, Math.floor((cap * 86400 - stock) / 86400)))
  if (given > 0) {
    await h.stripe(env, "POST", `/v1/subscriptions/${sub.id}`, { trial_end: String(base + given * 86400), proration_behavior: "none" })
  }
  return { given, paidEnd }
}

/** What the app shows, with a token for the gift when some is left. */
async function status(env, h, st, row, b, now, s) {
  const until = giftUntil(row, env, now)
  const out = {
    code: row.code,
    link: `${env.ORIGIN}/r/${row.code}`,
    until,
    invited: !!row.by,
    validated: !!row.validated,
    daysUsed: row.days,
    pending: row.pending,
    ok: row.ok,
    earned: row.earned,
    capped: row.capped,
    stockDays: Math.max(0, Math.floor((until - now) / DAY)),
    capDays: s.cap,
    inviteeDays: s.invitee,
    referrerDays: s.referrer,
    welcomeDays: s.welcome,
    programme: s.on,
    canEnterCode: s.on && !row.by && now - row.created <= INVITE_WINDOW,
    terms: `${env.ORIGIN}/terms`,
    // The rules as this server applies them, for the screen's steps.
    needDays: VALID_DAYS,
    needNetworks: 1,
    codeDays: INVITE_WINDOW / DAY,
    monthMax: s.monthMax,
    // Each friend invited: days of use seen (out of needDays) and whether it counted.
    friends: row.pending + row.ok > 0 ? await st.friendsOf(row.code) : [],
  }
  return { ...out, ...await gift(env, h, row, b.install, now, b.christmasPrivacy) }
}

/** One count for the dashboard, in Analytics Engine (never KV). */
function point(env, name, prop, b, n = 1) {
  if (!env.ANALYTICS) return
  const clean = (v, max) => String(v || "").toLowerCase().replace(/[^a-z0-9_.:-]/g, "").slice(0, max)
  try {
    env.ANALYTICS.writeDataPoint({ indexes: [name], blobs: [name, prop || "", clean(b?.version, 24) || "unknown", clean(b?.locale, 12) || "unknown", "", ""], doubles: [n] })
  } catch {}
}

export async function referralStats(env, now) {
  if (!env.REFERRALS_DO) return null
  return await store(env).stats(now)
}

// ---- The invitation page ----

const RELEASES = "https://github.com/kota-zo/Mosaik/releases"
let apkCache = null

/** The APK of the newest GitHub release (pre-releases too, until a stable one exists). */
async function latestApk() {
  if (apkCache && Date.now() - apkCache.at < 3600e3) return apkCache.url
  let url = `${RELEASES}/latest`
  try {
    const r = await fetch("https://api.github.com/repos/kota-zo/Mosaik/releases?per_page=10", {
      headers: { "user-agent": "mosaik-license-worker", accept: "application/vnd.github+json" },
      cf: { cacheTtl: 900, cacheEverything: true },
    })
    if (r.ok) {
      for (const rel of await r.json()) {
        if (rel.draft) continue
        const apk = (rel.assets || []).find(a => /\.apk$/i.test(a.name))
        if (apk) { url = apk.browser_download_url; break }
      }
    }
  } catch {}
  apkCache = { at: Date.now(), url }
  return url
}

const PAGE_TEXT = {
  en: {
    title: "A friend gives you free Premium",
    lead: "Mosaik puts all your messaging apps in one. With this invitation you get {w} days of Premium as soon as you open it, then {i} more days.",
    step1: "1. Download Mosaik", step1b: "Open the downloaded file to install it (Android may ask you to allow installs from your browser).",
    step2: "2. Open it with your invitation", open: "Open with my invitation",
    step3: "3. Use Mosaik on {d} different days with an account connected: your {i} extra days arrive by themselves.",
    manual: "Or type this code on Mosaik's welcome screen:",
    check: "First, a quick check that you are a person:",
    bad: "This invitation link is not valid. You can still download Mosaik.",
    ended: "The referral programme has ended. You can still download Mosaik.",
    terms: "Terms of the programme", download: "Download the app (APK)",
  },
  fr: {
    title: "Un ami t’offre Premium",
    lead: "Mosaik réunit toutes tes messageries dans une seule app. Avec cette invitation, tu reçois {w} jours de Premium dès la première ouverture, puis {i} jours de plus.",
    step1: "1. Télécharge Mosaik", step1b: "Ouvre le fichier téléchargé pour l’installer (Android peut demander d’autoriser les installations depuis ton navigateur).",
    step2: "2. Ouvre-le avec ton invitation", open: "Ouvrir avec mon invitation",
    step3: "3. Utilise Mosaik {d} jours différents avec un compte connecté : tes {i} jours en plus arrivent tout seuls.",
    manual: "Ou tape ce code sur l’écran d’accueil de Mosaik :",
    check: "D’abord, une vérification rapide que tu es une personne :",
    bad: "Ce lien d’invitation n’est pas valide. Tu peux quand même télécharger Mosaik.",
    ended: "Le programme de parrainage est terminé. Tu peux quand même télécharger Mosaik.",
    terms: "Conditions du programme", download: "Télécharger l’app (APK)",
  },
  de: {
    title: "Ein Freund schenkt dir Premium",
    lead: "Mosaik vereint alle deine Messenger in einer App. Mit dieser Einladung bekommst du {w} Tage Premium beim ersten Öffnen, dann {i} Tage mehr.",
    step1: "1. Lade Mosaik herunter", step1b: "Öffne die heruntergeladene Datei, um sie zu installieren (Android fragt eventuell, ob dein Browser Apps installieren darf).",
    step2: "2. Öffne es mit deiner Einladung", open: "Mit meiner Einladung öffnen",
    step3: "3. Nutze Mosaik an {d} verschiedenen Tagen mit einem verbundenen Konto: deine {i} zusätzlichen Tage kommen von selbst.",
    manual: "Oder gib diesen Code auf dem Willkommensbildschirm von Mosaik ein:",
    check: "Zuerst eine kurze Prüfung, dass du ein Mensch bist:",
    bad: "Dieser Einladungslink ist ungültig. Du kannst Mosaik trotzdem herunterladen.",
    ended: "Das Empfehlungsprogramm ist beendet. Du kannst Mosaik trotzdem herunterladen.",
    terms: "Bedingungen des Programms", download: "App herunterladen (APK)",
  },
  es: {
    title: "Un amigo te regala Premium",
    lead: "Mosaik reúne todas tus apps de mensajería en una. Con esta invitación recibes {w} días de Premium al abrirla, y luego {i} días más.",
    step1: "1. Descarga Mosaik", step1b: "Abre el archivo descargado para instalarlo (Android puede pedirte que permitas instalar desde tu navegador).",
    step2: "2. Ábrelo con tu invitación", open: "Abrir con mi invitación",
    step3: "3. Usa Mosaik {d} días distintos con una cuenta conectada: tus {i} días extra llegan solos.",
    manual: "O escribe este código en la pantalla de bienvenida de Mosaik:",
    check: "Primero, una comprobación rápida de que eres una persona:",
    bad: "Este enlace de invitación no es válido. Aun así puedes descargar Mosaik.",
    ended: "El programa de invitaciones ha terminado. Aun así puedes descargar Mosaik.",
    terms: "Condiciones del programa", download: "Descargar la app (APK)",
  },
  it: {
    title: "Un amico ti regala Premium",
    lead: "Mosaik riunisce tutte le tue app di messaggi in una. Con questo invito ricevi {w} giorni di Premium alla prima apertura, poi altri {i} giorni.",
    step1: "1. Scarica Mosaik", step1b: "Apri il file scaricato per installarlo (Android può chiederti di consentire le installazioni dal browser).",
    step2: "2. Aprilo con il tuo invito", open: "Apri con il mio invito",
    step3: "3. Usa Mosaik in {d} giorni diversi con un account collegato: i tuoi {i} giorni in più arrivano da soli.",
    manual: "Oppure scrivi questo codice nella schermata di benvenuto di Mosaik:",
    check: "Prima, un rapido controllo che sei una persona:",
    bad: "Questo link di invito non è valido. Puoi comunque scaricare Mosaik.",
    ended: "Il programma inviti è terminato. Puoi comunque scaricare Mosaik.",
    terms: "Condizioni del programma", download: "Scarica l’app (APK)",
  },
  pt: {
    title: "Um amigo te dá o Premium",
    lead: "O Mosaik junta todos os seus apps de mensagens em um só. Com este convite você ganha {w} dias de Premium ao abri-lo, e depois mais {i} dias.",
    step1: "1. Baixe o Mosaik", step1b: "Abra o arquivo baixado para instalá-lo (o Android pode pedir que você permita instalações pelo navegador).",
    step2: "2. Abra com o seu convite", open: "Abrir com o meu convite",
    step3: "3. Use o Mosaik em {d} dias diferentes com uma conta conectada: seus {i} dias extras chegam sozinhos.",
    manual: "Ou digite este código na tela de boas-vindas do Mosaik:",
    check: "Primeiro, uma verificação rápida de que você é uma pessoa:",
    bad: "Este link de convite não é válido. Você ainda pode baixar o Mosaik.",
    ended: "O programa de convites terminou. Você ainda pode baixar o Mosaik.",
    terms: "Condições do programa", download: "Baixar o app (APK)",
  },
}

/** GET /r/<CODE>: download the APK, then open the app with the code. No tracking: the page
 *  counts nothing and keeps nothing; the code reaches the server only from the app. */
export async function invitePage(url, req, env) {
  const code = normCode(decodeURIComponent(url.pathname.slice(3)))
  const lang = langOf(req, url)
  const t = PAGE_TEXT[lang]
  const s = referralSettings(env)
  const valid = /^[A-Z0-9]{8}$/.test(code)
  const apk = await latestApk()
  const esc = v => String(v).replace(/[&<>"]/g, ch => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" }[ch]))
  const open = `mosaik://invite?code=${encodeURIComponent(code)}`
  const lead = t.lead.replace("{w}", s.welcome).replace("{i}", s.invitee)
  const body = !s.on ? `<p>${t.ended}</p><a class="b" href="${esc(apk)}">${t.download}</a>`
    : !valid ? `<p>${t.bad}</p><a class="b" href="${esc(apk)}">${t.download}</a>`
    : `<p>${esc(lead)}</p>
<h2>${t.step1}</h2><a class="b" href="${esc(apk)}">${t.download}</a><p class="dim">${t.step1b}</p>
<h2>${t.step2}</h2>${turnstileOn(env)
    ? `<p class="dim">${t.check}</p><div class="cf-turnstile" data-sitekey="${esc(env.TURNSTILE_SITEKEY)}" data-callback="passed"></div>
<a class="b off" id="open" href="#">${t.open}</a>
<script>function passed(token){fetch(location.pathname.replace(/\/$/,"")+"/ticket",{method:"POST",headers:{"content-type":"application/json"},body:JSON.stringify({token})})
.then(r=>r.json()).then(j=>{if(!j.ticket)return;const a=document.getElementById("open");a.href=${JSON.stringify(open)}+"&t="+encodeURIComponent(j.ticket);a.className="b"})}</script>
<script src="https://challenges.cloudflare.com/turnstile/v0/api.js" async defer></script>`
    : `<a class="b" href="${esc(open)}">${t.open}</a>
<p class="dim">${t.manual}</p><p class="code">${esc(code)}</p>`}
<p style="margin-top:28px"><b>${esc(t.step3.replace("{d}", VALID_DAYS).replace("{i}", s.invitee))}</b></p>`
  const html = `<!doctype html><html lang="${lang}"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<meta name="robots" content="noindex"><title>${t.title}</title><style>body{font:17px/1.5 system-ui,sans-serif;max-width:30em;margin:8vh auto;padding:0 20px;background:#0b0b10;color:#eee}
h2{font-size:17px;margin:28px 0 8px}a.b.off{opacity:.4;pointer-events:none}a.b{display:block;text-align:center;background:#7c5cff;color:#fff;padding:14px;border-radius:14px;text-decoration:none;font-weight:600}
.dim{color:#999;font-size:15px}.code{font:600 22px ui-monospace,monospace;letter-spacing:2px;text-align:center}footer{margin-top:36px;font-size:14px}footer a{color:#a99bff}</style>
<h1>${t.title}</h1>${body}<footer><a href="/terms">${t.terms}</a></footer></html>`
  return new Response(html, { headers: { "content-type": "text/html; charset=utf-8", "cache-control": "no-store", "referrer-policy": "no-referrer" } })
}
