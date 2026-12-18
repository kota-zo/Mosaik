import { DurableObject } from "cloudflare:workers"

// mosaik-mcp Free's discovery pack (15 trial sends, 3 trial calls, 10 runs over HTTP), counted
// here rather than only in the install's own database: a new data folder, or a counter reset in
// that database, would otherwise give the pack again, as many times as one likes.
//
// What is counted: each messaging account connected to the install, by a fingerprint the install
// makes (PBKDF2 of the network and the account's ID: the server never sees a phone number or a
// username), and the install itself. A trial is used by all of them at once; what is left is the
// pack minus the most any of them used. One object for all, its SQLite the only record: requests
// are handled one after the other, so two at once can't both take the last trial.

export const TRIAL_TOTALS = { send: 15, call: 3, trigger: 10 }

export class McpTrials extends DurableObject {
  constructor(ctx, env) {
    super(ctx, env)
    this.sql = ctx.storage.sql
    this.sql.exec("CREATE TABLE IF NOT EXISTS used(who TEXT NOT NULL, kind TEXT NOT NULL, n INTEGER NOT NULL, PRIMARY KEY (who, kind))")
  }

  most(kind, who) {
    let m = 0
    for (const w of who) {
      const r = this.sql.exec("SELECT n FROM used WHERE who=? AND kind=?", w, kind).toArray()[0]
      if (r && r.n > m) m = r.n
    }
    return m
  }

  /** What is left for these (no trial taken). */
  async left(kind, who) {
    return Math.max(0, TRIAL_TOTALS[kind] - this.most(kind, who))
  }

  /** Takes one trial for all of them: { ok, left } (ok false when none is left). */
  async take(kind, who) {
    return this.ctx.storage.transactionSync(() => {
      const total = TRIAL_TOTALS[kind]
      const most = this.most(kind, who)
      if (most >= total) return { ok: false, left: 0 }
      for (const w of who) {
        this.sql.exec("INSERT INTO used(who, kind, n) VALUES (?,?,1) ON CONFLICT(who, kind) DO UPDATE SET n = n + 1", w, kind)
      }
      return { ok: true, left: total - (most + 1) }
    })
  }

  /** Gives one back (what it was taken for didn't happen). */
  async giveBack(kind, who) {
    return this.ctx.storage.transactionSync(() => {
      for (const w of who) this.sql.exec("UPDATE used SET n = n - 1 WHERE who=? AND kind=? AND n > 0", w, kind)
      return { ok: true, left: Math.max(0, TRIAL_TOTALS[kind] - this.most(kind, who)) }
    })
  }
}

/** POST /mcp/trial {install, kind, accounts: [fingerprint], op: "take" | "give_back" | "left"}. */
export async function mcpTrial(req, env, { body, json, Problem, checkInstall, hash }) {
  const b = await body(req)
  checkInstall(b.install)
  const kind = String(b.kind || "")
  if (!(kind in TRIAL_TOTALS)) throw new Problem("bad trial kind")
  const accounts = Array.isArray(b.accounts) ? b.accounts : []
  if (accounts.length > 64 || !accounts.every((a) => typeof a === "string" && /^[a-f0-9]{64}$/.test(a))) throw new Problem("bad accounts")
  const op = String(b.op || "take")
  if (!["take", "give_back", "left"].includes(op)) throw new Problem("bad op")
  if (!env.MCP_TRIALS) throw new Problem("trials unavailable", 503)
  // The install hashed like the accounts' fingerprints (never kept as sent).
  const who = [...new Set([`i:${await hash(b.install)}`, ...accounts.map((a) => `a:${a}`)])]
  const stub = env.MCP_TRIALS.get(env.MCP_TRIALS.idFromName("all"))
  if (op === "left") return json({ ok: true, left: await stub.left(kind, who) })
  return json(op === "take" ? await stub.take(kind, who) : await stub.giveBack(kind, who))
}
