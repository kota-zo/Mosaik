import { DurableObject } from "cloudflare:workers"

// The phones on a licence ("seats"): one SQLite-backed Durable Object per licence key.
//
// The licence itself (plan, status, Stripe subscription) stays in KV, written by the checkout and
// the webhooks. Its phones used to be there too, but KV is eventually consistent: phones
// activating a key posted online at the same moment each read the same list and each got a
// token, so the per-month and per-licence limits did not hold. Here every request for one key is
// handled by one object, one after the other, and its SQLite is the only record of the phones.
//
// A key that already had phones in KV brings them along the first time its object is used
// (`seed`): nothing changes for the phones already on it.

const SEEN_EVERY = 7 * 86400e3 // "seen" only orders phones for replacement: a week's precision
const MONTH = 30 * 86400e3

export class LicenceSeats extends DurableObject {
  constructor(ctx, env) {
    super(ctx, env)
    this.sql = ctx.storage.sql
    this.sql.exec("CREATE TABLE IF NOT EXISTS seat(dev TEXT PRIMARY KEY, seen INTEGER NOT NULL)")
    this.sql.exec("CREATE TABLE IF NOT EXISTS joined(at INTEGER NOT NULL)")
    this.sql.exec("CREATE TABLE IF NOT EXISTS meta(k TEXT PRIMARY KEY, v TEXT NOT NULL)")
  }

  one(q, ...args) {
    return this.sql.exec(q, ...args).toArray()[0] || null
  }

  /** The phones and joins the licence had in KV, taken once. */
  seed(seed) {
    if (this.one("SELECT v FROM meta WHERE k='seeded'")) return
    for (const d of Array.isArray(seed?.devices) ? seed.devices : []) {
      if (typeof d?.id === "string" && d.id) this.sql.exec("INSERT OR IGNORE INTO seat(dev, seen) VALUES (?,?)", d.id, Number(d.seen) || 0)
    }
    for (const t of Array.isArray(seed?.joins) ? seed.joins : []) {
      if (Number.isFinite(Number(t))) this.sql.exec("INSERT INTO joined(at) VALUES (?)", Number(t))
    }
    this.sql.exec("INSERT INTO meta(k, v) VALUES ('seeded', '1')")
  }

  /**
   * A phone asks for a token. Known: its "seen" moves on (weekly). New: it joins unless the
   * licence took `most` new phones in 30 days, and pushes out the phone not seen for the longest
   * past `max`. A renewal (`refreshing`) never joins: that phone was pushed out.
   * Returns "ok", "replaced" or "too many".
   */
  async take(dev, now, max, most, refreshing, seed) {
    return this.ctx.storage.transactionSync(() => {
      this.seed(seed)
      const known = this.one("SELECT seen FROM seat WHERE dev=?", dev)
      if (known) {
        if (now - known.seen > SEEN_EVERY) this.sql.exec("UPDATE seat SET seen=? WHERE dev=?", now, dev)
        return "ok"
      }
      if (refreshing) return "replaced"
      this.sql.exec("DELETE FROM joined WHERE at <= ?", now - MONTH)
      if ((this.one("SELECT COUNT(*) AS n FROM joined")?.n || 0) >= most) return "too many"
      this.sql.exec("INSERT INTO joined(at) VALUES (?)", now)
      this.sql.exec("INSERT INTO seat(dev, seen) VALUES (?,?)", dev, now)
      this.sql.exec("DELETE FROM seat WHERE dev NOT IN (SELECT dev FROM seat ORDER BY seen DESC, rowid DESC LIMIT ?)", Math.max(1, max))
      return "ok"
    })
  }

  /** How many phones or computers the licence is on. */
  async count(seed) {
    return this.ctx.storage.transactionSync(() => {
      this.seed(seed)
      return this.one("SELECT COUNT(*) AS n FROM seat")?.n || 0
    })
  }

  /** Whether `dev` is one of the licence's phones. */
  async has(dev, seed) {
    return this.ctx.storage.transactionSync(() => {
      this.seed(seed)
      return !!this.one("SELECT 1 AS x FROM seat WHERE dev=?", dev)
    })
  }
}

/** The seats object of a licence key. */
export function seatsOf(env, key) {
  return env.SEATS_DO.get(env.SEATS_DO.idFromName(`seats:${key}`))
}

/** Whether the phone `dev` (hashed install) is on the licence `key` (its KV record `lic`). */
export async function onLicence(env, key, lic, dev) {
  if (!env.SEATS_DO) return !!lic?.devices?.some(d => d.id === dev)
  return await seatsOf(env, key).has(dev, { devices: lic?.devices, joins: lic?.joins })
}

/** How many devices are on the licence `key` (its KV record `lic`). */
export async function seatCount(env, key, lic) {
  if (!env.SEATS_DO) return Array.isArray(lic?.devices) ? lic.devices.length : 0
  return await seatsOf(env, key).count({ devices: lic?.devices, joins: lic?.joins })
}
