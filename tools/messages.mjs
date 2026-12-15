// Messages to one phone: a reply to a report or an idea, shown once by the app as a popup
// (within 6 hours, when it is opened). The phone is named by the reference its report or idea
// carries (22 characters, "install" in the dashboard's data and /admin's JSON).
//
//   export LICENSE_SERVER=https://<worker>   ADMIN_KEY=<the Worker's ADMIN_KEY>
//   node tools/messages.mjs send <reference> "Thanks, it's fixed in 1.0.0-beta.6!" [https://link]
//   node tools/messages.mjs list <reference>      what was written, and when the phone got it
//   node tools/messages.mjs delete <reference> [message id]
//
// Text only (600 characters at most), with at most one https link to github.com, discord.gg,
// discord.com, mosaik.chat or the licence server itself.

const server = (process.env.LICENSE_SERVER || "").replace(/\/$/, "")
const key = process.env.ADMIN_KEY || ""
if (!server || !key) {
  console.error("Set LICENSE_SERVER and ADMIN_KEY first.")
  process.exit(1)
}
const [cmd, to, a, b] = process.argv.slice(2)
if (!["send", "list", "delete"].includes(cmd) || !to) {
  console.error("node tools/messages.mjs send|list|delete <reference> …")
  process.exit(1)
}

const base = `${server}/admin/messages`
const headers = { "x-admin-key": key, "content-type": "application/json" }
const q = new URLSearchParams({ to })
let r
if (cmd === "send") {
  if (!a) {
    console.error('node tools/messages.mjs send <reference> "text" [https://link]')
    process.exit(1)
  }
  r = await fetch(base, { method: "POST", headers, body: JSON.stringify({ to, text: a, url: b || "" }) })
} else if (cmd === "list") {
  r = await fetch(`${base}?${q}`, { headers })
} else {
  if (a) q.set("id", a)
  r = await fetch(`${base}?${q}`, { method: "DELETE", headers })
}
const v = await r.json().catch(() => ({}))
if (!r.ok) {
  console.error(`${r.status}: ${v.error || "error"}`)
  process.exit(1)
}
if (cmd === "send") console.log(`written (${v.message.id}): the phone gets it the next time the app asks, within 6 hours of opening`)
else for (const m of v.messages || []) console.log(`${m.id}  ${m.at}  ${m.delivered ? `delivered ${m.delivered}` : "not delivered yet"}\n    ${m.text}${m.url ? `\n    ${m.url}` : ""}`)
if (cmd === "list" && !(v.messages || []).length) console.log("no message")
