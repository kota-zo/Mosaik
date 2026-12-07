// The popups the app shows (a message, a share button, a free Premium trial), kept on the
// licence server, so they change without a new version.
//
//   export LICENSE_SERVER=https://<worker>   ADMIN_KEY=<the Worker's ADMIN_KEY>
//   node tools/popups.mjs list              what the phones get now
//   node tools/popups.mjs get > popups.json the list, to edit
//   node tools/popups.mjs set popups.json   replaces the list (checked by the server first)
//   node tools/popups.mjs reset             back to the defaults built into the Worker
//
// A popup (texts: a string, or {"en": …, "fr": …}):
//   {"id": "share-friends-2", "emoji": "🧩", "title": {…}, "text": {…}, "button": {…}, "later": {…},
//    "action": "share", "share_text": {…},          // or "trial" with "trial": {"days": 7, "tier": "premium"},
//                                                   // "url" with "url", "premium", "close"
//    "tiers": ["free"], "min_version": 17, "min_days": 3, "from": "2027-01-01", "until": "2027-02-01",
//    "share": 100, "repeat_days": 0}
// A new id is a new popup: each phone shows one id once (or again after repeat_days).
// A trial popup is offered only to phones that never had a free trial, once each.

import { readFileSync } from "node:fs"

const server = (process.env.LICENSE_SERVER || "").replace(/\/$/, "")
const key = process.env.ADMIN_KEY || ""
if (!server || !key) {
  console.error("Set LICENSE_SERVER and ADMIN_KEY first.")
  process.exit(1)
}
const url = `${server}/admin/popups`
const headers = { "x-admin-key": key, "content-type": "application/json" }
const [cmd, file] = process.argv.slice(2)

async function call(method, body) {
  const r = await fetch(url, { method, headers, body })
  const v = await r.json().catch(() => ({}))
  if (!r.ok) {
    console.error(`${r.status}: ${v.error || "error"}`)
    process.exit(1)
  }
  return v
}

if (cmd === "list") {
  const v = await call("GET")
  console.log(v.defaults ? "(the Worker's defaults)" : "(set with this tool)")
  for (const p of v.popups) {
    const title = typeof p.title === "string" ? p.title : p.title?.fr || p.title?.en
    const who = [p.tiers ? p.tiers.join("/") : "everyone", p.min_version && `version ≥ ${p.min_version}`, p.min_days && `${p.min_days}+ days`, p.share != null && `${p.share}%`, p.from && `from ${p.from}`, p.until && `until ${p.until}`].filter(Boolean).join(", ")
    console.log(`- ${p.id}  [${p.action}]  ${p.emoji || ""} ${title}  (${who})`)
  }
} else if (cmd === "get") {
  console.log(JSON.stringify((await call("GET")).popups, null, 2))
} else if (cmd === "set" && file) {
  const list = JSON.parse(readFileSync(file, "utf8"))
  const v = await call("PUT", JSON.stringify(list))
  console.log(`${v.popups} popup(s) online.`)
} else if (cmd === "reset") {
  await call("DELETE")
  console.log("Back to the Worker's defaults.")
} else {
  console.error("node tools/popups.mjs list | get | set <file.json> | reset")
  process.exit(1)
}
