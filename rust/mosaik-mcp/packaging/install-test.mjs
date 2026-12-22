// What a new user does, on a throwaway computer (GitHub's Windows and Mac machines): the npm
// package, the server as an AI app starts it, setup, doctor, the background service, the bundle
// for Claude Desktop. It writes in the home folder: never on a computer someone uses.
//   CI=true node install-test.mjs [version | installed (npm install -g done)]       (MOSAIK_BIN=<program>: that one instead of npm's)
import { spawn, execSync } from "node:child_process"
import { existsSync, mkdirSync, readFileSync, writeFileSync, statSync } from "node:fs"
import { homedir } from "node:os"
import { join, dirname } from "node:path"

if (!process.env.CI) { console.error("Only on a throwaway machine (CI=true)."); process.exit(2) }
const version = process.argv[2] || "latest"
const win = process.platform === "win32"
const own = process.env.MOSAIK_BIN
const base = own ? [own] : ["npx", "-y", version === "installed" ? "mosaik-mcp" : `mosaik-mcp@${version}`]
const q = s => (win && /[\s"]/.test(s) ? `"${s.replace(/"/g, '\\"')}"` : s)
// Every program started here: stopped at the end, whatever failed on the way.
const children = new Set()
const start = (cmd, args, env = {}) => {
  // npm's programs are .cmd files on Windows: through the shell there.
  const shell = win && !/\.exe$/i.test(cmd)
  const p = spawn(shell ? q(cmd) : cmd, shell ? args.map(q) : args, { shell, env: { ...process.env, ...env }, stdio: ["pipe", "pipe", "pipe"] })
  children.add(p)
  p.once("exit", () => children.delete(p))
  p.once("error", () => children.delete(p))
  return p
}
const run = (args, { secs = 180, env } = {}) => new Promise(done => {
  const p = start(base[0], [...base.slice(1), ...args], env)
  let out = ""
  for (const s of [p.stdout, p.stderr]) s.on("data", d => (out += d))
  p.stdin.end()
  const t = setTimeout(() => { out += "\n[timed out]"; p.kill() }, secs * 1000)
  p.on("exit", code => { clearTimeout(t); setTimeout(() => done({ code, out }), 300) })
  p.on("error", e => done({ code: -1, out: out + e }))
})
/** An MCP session, as an app opens it. */
const session = async (cmd, args, env) => {
  const p = start(cmd, args, env)
  let buf = "", err = "", id = 0
  const waiting = new Map()
  p.stderr.on("data", d => (err += d))
  p.on("error", e => (err += e))
  p.stdout.on("data", d => {
    buf += d
    for (let i; (i = buf.indexOf("\n")) >= 0; buf = buf.slice(i + 1)) {
      const l = buf.slice(0, i).trim()
      if (!l) continue
      let m
      try { m = JSON.parse(l) } catch { err += `\n[not JSON on stdout] ${l}`; continue }
      waiting.get(m.id)?.(m)
    }
  })
  const rpc = (method, params) => new Promise((ok, no) => {
    const n = ++id
    const t = setTimeout(() => no(new Error(`${method}: no answer\n${err.slice(-1500)}`)), 120_000)
    p.on("exit", c => { clearTimeout(t); no(new Error(`${method}: stopped (${c})\n${err.slice(-1500)}`)) })
    waiting.set(n, m => { clearTimeout(t); m.error ? no(new Error(JSON.stringify(m.error))) : ok(m.result) })
    p.stdin.write(JSON.stringify({ jsonrpc: "2.0", id: n, method, params }) + "\n")
  })
  const close = () => new Promise(ok => { const t = setTimeout(() => { p.kill(); ok("killed") }, 20_000); p.once("exit", c => { clearTimeout(t); ok(c) }); p.stdin.end() })
  try {
  const info = await rpc("initialize", { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "install-test", version: "1" } })
  p.stdin.write('{"jsonrpc":"2.0","method":"notifications/initialized"}\n')
  const tools = (await rpc("tools/list", {})).tools.map(t => t.name)
  const status = await rpc("tools/call", { name: "get_status", arguments: {} })
  return { info, tools, status: status.content?.[0]?.text ?? "", error: status.isError, close }
  } catch (e) { p.kill(); throw e }
}

let bad = 0
const check = async (name, f) => {
  const t = Date.now()
  try { const note = await f(); console.log(`ok    ${name} (${((Date.now() - t) / 1000).toFixed(1)} s)${note ? `: ${note}` : ""}`) }
  catch (e) { bad++; console.log(`FAIL  ${name}\n${String(e.message || e).split("\n").map(l => "      " + l).join("\n")}`) }
}
const assert = (x, why) => { if (!x) throw new Error(why) }
const write = (f, v) => { mkdirSync(dirname(f), { recursive: true }); writeFileSync(f, JSON.stringify(v, null, 2), { mode: 0o600 }) }
const read = f => JSON.parse(readFileSync(f, "utf8"))

console.log(`${process.platform}-${process.arch}, Node ${process.version}, ${own || `mosaik-mcp@${version}`}\n`)

await check("the program downloads and starts", async () => {
  const r = await run(["--version"], { secs: 300 })
  assert(r.code === 0 && /\d+\.\d+\.\d+/.test(r.out), r.out)
  return r.out.trim().split("\n").pop()
})
await check("the server answers an AI app and closes", async () => {
  const s = await session(base[0], base.slice(1))
  assert(!s.error, s.status)
  const how = await s.close()
  assert(how === 0, `closed with ${how}`)
  return `${s.tools.length} tools; ${JSON.parse(s.status).keyring}`
})
const cursor = join(homedir(), ".cursor", "mcp.json")
const desktop = win ? join(process.env.APPDATA, "Claude", "claude_desktop_config.json") : join(homedir(), "Library/Application Support/Claude/claude_desktop_config.json")
write(cursor, { mcpServers: { other: { command: "x", env: { KEY: "not-a-real-key" } }, mosaik: { command: "npx", args: ["-y", "mosaik-mcp", "--tools", "read"] } } })
mkdirSync(dirname(desktop), { recursive: true })
// Twice: the second one finds what the first wrote, and must leave it working.
for (const again of ["", " again"]) await check(`setup --yes${again}`, async () => {
  const r = await run(["setup", "--yes"], { secs: 300 })
  console.log(r.out.split("\n").map(l => "      | " + l).join("\n"))
  assert(r.code === 0, `exit ${r.code}`)
})
await check("setup again keeps Cursor's read-only tools, the other server and the file's permissions", async () => {
  const v = read(cursor).mcpServers
  assert(v.other?.env?.KEY, "the other server is gone")
  assert(v.mosaik.args.join(" ").includes("--tools read"), JSON.stringify(v.mosaik))
  if (!win) assert((statSync(cursor).mode & 0o77) === 0, (statSync(cursor).mode & 0o777).toString(8))
})
for (const [name, file] of [["Cursor", cursor], ["Claude Desktop", desktop]]) {
  await check(`${name} starts what setup wrote`, async () => {
    const e = read(file).mcpServers.mosaik
    // A desktop app has a short PATH: the system's own folders (and Node's on Windows).
    const env = win ? {} : { PATH: "/usr/bin:/bin:/usr/sbin:/sbin" }
    const s = await session(e.command, e.args, env)
    await s.close()
    return `${e.command} ${e.args.join(" ")} → ${s.tools.length} tools`
  })
}
for (const [cli, args] of [["claude", "mcp list"], ["codex", "mcp get mosaik"]]) {
  await check(`${cli} has it`, async () => {
    const out = execSync(`${cli} ${args}`, { encoding: "utf8", timeout: 120_000, stdio: ["ignore", "pipe", "pipe"] })
    assert(/mosaik/.test(out) && !/failed/i.test(out), out)
    return out.trim().split("\n").filter(l => /mosaik|args/.test(l)).join(" ").trim()
  })
}
await check("the background service runs", async () => {
  await new Promise(r => setTimeout(r, 4000))
  const r = await run(["daemon", "status"])
  console.log(r.out.split("\n").map(l => "      | " + l).join("\n"))
  assert(r.code === 0 && !/not running/i.test(r.out), `exit ${r.code}`)
})
await check("doctor", async () => {
  const r = await run(["doctor"])
  console.log(r.out.split("\n").map(l => "      | " + l).join("\n"))
  assert(r.code === 0, `exit ${r.code}`)
})
await check("the voice of this computer speaks", async () => {
  const r = await run(["tool", "voice", JSON.stringify({ action: "test" })])
  console.log(r.out.slice(0, 1500).split("\n").map(l => "      | " + l).join("\n"))
  assert(/"text_to_speech"[^]*"ok": true/.test(r.out), `exit ${r.code}`)
})
await check("local transcription installs, or says why it can't", async () => {
  const r = await run(["whisper", "install", "tiny"], { secs: 300 })
  assert(r.code === 0 || /AVX2/.test(r.out), r.out)
  return r.out.trim().split("\n").pop()
})
await check("the service is removed", async () => {
  const r = await run(["daemon", "uninstall"])
  assert(r.code === 0, r.out)
})
if (process.env.MOSAIK_BUNDLE) {
  await check("Claude Desktop's bundle, with its default tools, can connect a first account", async () => {
    const dir = process.env.MOSAIK_BUNDLE
    const m = read(join(dir, "manifest.json"))
    const exe = ["server/mosaik-mcp.exe", "server/mosaik-mcp"].map(f => join(dir, f)).find(existsSync)
    const s = await session(exe, ["serve"], { MOSAIK_MCP_TOOLS: m.user_config.tools.default, MOSAIK_MCP_DATA: "" })
    await s.close()
    assert(s.tools.includes("login_start"), `${m.user_config.tools.default}: ${s.tools.join(", ")}`)
    return `${s.tools.length} tools`
  })
}
for (const p of children) p.kill()
console.log(bad ? `\n${bad} failed` : "\nall ok")
process.exit(bad ? 1 : 0)
