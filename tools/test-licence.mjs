// Makes a signed test licence for one install, with the app's tier and mosaik-mcp's chosen apart,
// to try the plans locally (nothing sent anywhere).
//   node tools/test-licence.mjs --data-dir <dir> [--app free|plus|premium|privacy] [--mcp free|pro|agent]
//                               [--days 14] [--old] [--print]
// The signing key comes from SIGNING_KEY (the private key printed by tools/premium-keys.mjs, as
// base64 PKCS#8): use a test pair, and a build made with its public key (PREMIUM_PUBLIC_KEY), never
// the real one. The token is written to <dir>/premium.json for the install of <dir>/install-id
// (the engine's data folder; mosaik-mcp's is its --data-dir). --old leaves out the app and mcp
// tiers, as the tokens issued before them (the engine reads them as MCP Free). --print only prints.
import { createHash } from "node:crypto"
import { readFileSync, writeFileSync, existsSync } from "node:fs"
import { join } from "node:path"

const arg = (name, def) => {
  const i = process.argv.indexOf(`--${name}`)
  return i > 0 && process.argv[i + 1] && !process.argv[i + 1].startsWith("--") ? process.argv[i + 1] : def
}
const flag = name => process.argv.includes(`--${name}`)
const fail = m => { console.error(m); process.exit(1) }

const dir = arg("data-dir")
if (!dir) fail("--data-dir <the engine's data folder> is needed")
const app = arg("app", "free")
const mcp = arg("mcp", "free")
if (!["free", "plus", "premium", "privacy"].includes(app)) fail("--app: free, plus, premium or privacy")
if (!["free", "pro", "agent"].includes(mcp)) fail("--mcp: free, pro or agent")
const days = Number(arg("days", "14"))
if (!(days > 0 && days <= 366)) fail("--days: 1 to 366")
if (!process.env.SIGNING_KEY) fail("SIGNING_KEY (a test private key from tools/premium-keys.mjs) is needed")

const idFile = join(dir, "install-id")
if (!existsSync(idFile)) fail(`${idFile} not found: start mosaik-mcp (or the app) once with this data folder first`)
const install = readFileSync(idFile, "utf8").trim()
if (!/^[0-9a-f]{32}$/.test(install)) fail("install-id is not an install ID")
// As the engine (premium.rs device_hash) and the Worker tie a token to an install.
const device = createHash("sha256").update(`omnichat-device:${install}`).digest("base64url").slice(0, 22)

// The plan the tiers stand for (the Worker's names); "free"/"free": no plan at all.
const plan = mcp !== "free" ? `mcp_${mcp}_monthly` : app !== "free" ? `${app}_monthly` : ""
if (!plan) fail("--app free --mcp free is no licence at all: delete premium.json instead")
const now = Math.floor(Date.now() / 1000)
const claims = { v: 1, k: "TESTLICE", p: plan, d: device, e: now + days * 86400, i: now }
if (!flag("old")) Object.assign(claims, { a: mcp !== "free" ? "premium" : app, m: mcp })

const key = await crypto.subtle.importKey("pkcs8", Buffer.from(process.env.SIGNING_KEY, "base64"), { name: "Ed25519" }, false, ["sign"])
const body = Buffer.from(JSON.stringify(claims)).toString("base64url")
const sig = Buffer.from(await crypto.subtle.sign({ name: "Ed25519" }, key, new TextEncoder().encode(body))).toString("base64url")
const token = `${body}.${sig}`
if (flag("print")) {
  console.log(token)
} else {
  // No licence key: the engine then never asks the server to renew it (it stays a local test).
  writeFileSync(join(dir, "premium.json"), JSON.stringify({ token }), { mode: 0o600 })
  console.log(`${join(dir, "premium.json")}: ${plan} (app ${claims.a || "from the plan"}, mcp ${claims.m || "free (old token)"}), ${days} days`)
}
