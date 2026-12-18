// mosaik-mcp Free's trials counted on the server (trials.js), under `wrangler dev`: a new install
// with the same messaging account gets nothing more; two accounts share one pack; a trial given
// back can be used again; bad requests are refused.
//
//   node server/license/test/mcp-trials.mjs
import { spawn } from "node:child_process"
import { mkdtempSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join, dirname, resolve } from "node:path"
import { fileURLToPath } from "node:url"
import assert from "node:assert/strict"

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..", "..")
const PORT = 9600 + Math.floor(Math.random() * 100)
const origin = `http://127.0.0.1:${PORT}`
const dir = mkdtempSync(join(tmpdir(), "mosaik-trials-"))
const conf = join(dir, "main.toml")
writeFileSync(conf, `name = "mosaik-trials-test"
main = ${JSON.stringify(join(root, "server", "license", "worker.js"))}
compatibility_date = "2026-11-01"
[[rules]]
type = "Text"
globs = ["**/*.txt"]
fallthrough = true
[[durable_objects.bindings]]
name = "MCP_TRIALS"
class_name = "McpTrials"
[[migrations]]
tag = "v1"
new_sqlite_classes = ["McpTrials"]
[[kv_namespaces]]
binding = "LICENSES"
id = "test"
[vars]
ORIGIN = "${origin}"
TEST_MODE = "1"
PRICES = '{}'
`)
let log = ""
const w = spawn("npx", ["--yes", "wrangler@4", "dev", "-c", conf, "--ip", "127.0.0.1", "--port", String(PORT),
  "--persist-to", join(dir, "state"), "--show-interactive-dev-session=false"], { stdio: ["ignore", "pipe", "pipe"], detached: true })
w.stdout.on("data", (d) => (log += d))
w.stderr.on("data", (d) => (log += d))
const stop = () => { try { process.kill(-w.pid, "SIGTERM") } catch {} }
try {
  for (let i = 0; ; i++) {
    try { if ((await fetch(`${origin}/terms`)).ok) break } catch {}
    if (i > 120) throw new Error("wrangler dev did not start\n" + log)
    await new Promise((r) => setTimeout(r, 500))
  }
  const hex = (c, n) => c.repeat(n)
  const post = async (b) => { const r = await fetch(`${origin}/mcp/trial`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(b) }); return { status: r.status, ...(await r.json()) } }
  const A = hex("a", 64), B = hex("b", 64)
  const i1 = hex("1", 32), i2 = hex("2", 32), i3 = hex("3", 32)

  // 3 calls for install 1 with account A.
  for (let n = 2; n >= 0; n--) assert.deepEqual(await post({ install: i1, kind: "call", accounts: [A] }), { status: 200, ok: true, left: n })
  assert.deepEqual(await post({ install: i1, kind: "call", accounts: [A] }), { status: 200, ok: false, left: 0 })
  // A new data folder (new install), same account: nothing more.
  assert.deepEqual(await post({ install: i2, kind: "call", accounts: [A] }), { status: 200, ok: false, left: 0 })
  // Another account added to it: still the most used, nothing more.
  assert.deepEqual(await post({ install: i2, kind: "call", accounts: [B, A] }), { status: 200, ok: false, left: 0 })
  // Each kind has its own pack.
  assert.deepEqual(await post({ install: i2, kind: "send", accounts: [A] }), { status: 200, ok: true, left: 14 })
  // A trial given back can be used again.
  assert.equal((await post({ install: i2, kind: "send", accounts: [A], op: "give_back" })).left, 15)
  assert.equal((await post({ install: i2, kind: "send", accounts: [A], op: "left" })).left, 15)
  // A fresh install with a fresh account: the whole pack.
  assert.equal((await post({ install: i3, kind: "call", accounts: [B], op: "left" })).left, 3)
  // B used through i2 above? No: refused takes count nothing.
  assert.equal((await post({ install: i3, kind: "call", accounts: [B] })).left, 2)
  // Refused: bad install, kind, account, op.
  assert.equal((await post({ install: "x", kind: "call", accounts: [] })).status, 400)
  assert.equal((await post({ install: i1, kind: "free_money", accounts: [] })).status, 400)
  assert.equal((await post({ install: i1, kind: "call", accounts: ["+33600000000"] })).status, 400)
  assert.equal((await post({ install: i1, kind: "call", accounts: [], op: "reset" })).status, 400)
  console.log("mcp trials: ok")
} finally {
  stop()
}
