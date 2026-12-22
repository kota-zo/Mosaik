// The npm wrapper (packaging/npm/bin/mosaik-mcp.js), nothing real reached: a copy of the package
// whose checksums name a small stand-in program, served on 127.0.0.1. Checks that the download's
// progress (MB and percent) goes to stderr only, in a client's log and in a terminal's way, that
// stdout carries the program's output and nothing else, that the second run downloads nothing,
// and that a changed program is refused.
//
//   node rust/mosaik-mcp/packaging/npm-test.mjs
import { spawn } from "node:child_process"
import { createServer } from "node:http"
import { mkdtempSync, cpSync, writeFileSync, rmSync, readFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join, dirname } from "node:path"
import { fileURLToPath } from "node:url"
import { gzipSync } from "node:zlib"
import { createHash, randomBytes } from "node:crypto"
import assert from "node:assert/strict"

if (process.platform === "win32") { console.log("skipped on Windows (the stand-in program is a shell script)"); process.exit(0) }
const here = dirname(fileURLToPath(import.meta.url))
const dir = mkdtempSync(join(tmpdir(), "mosaik-npm-"))
const pkg = join(dir, "pkg")
cpSync(join(here, "npm"), pkg, { recursive: true })
const { version } = JSON.parse(readFileSync(join(pkg, "package.json"), "utf8"))
const platform = `${process.platform}-${process.arch}`

// ~3 MB, incompressible (random bytes after the script's exit), so the progress shows.
const program = Buffer.concat([Buffer.from('#!/bin/sh\n[ "$1" = "signal" ] && kill -TERM "$$"\necho "program says: $*"\nexit 0\n'), randomBytes(3_000_000)])
let gz = gzipSync(program)
writeFileSync(join(pkg, "checksums.json"), JSON.stringify({ [platform]: createHash("sha256").update(program).digest("hex") }))
let served = 0
const server = createServer((req, res) => {
  if (req.url !== `/mosaik-mcp-${version}-${platform}.gz`) { res.writeHead(404); return res.end() }
  served++
  res.writeHead(200, { "content-length": gz.length })
  // In pieces, as a real download comes.
  let i = 0
  const next = () => { if (i >= gz.length) return res.end(); res.write(gz.subarray(i, i + 64 * 1024)); i += 64 * 1024; setImmediate(next) }
  next()
})
await new Promise(r => server.listen(0, "127.0.0.1", r))
const env = { ...process.env, MOSAIK_MCP_DOWNLOAD: `http://127.0.0.1:${server.address().port}`, MOSAIK_MCP_CACHE: join(dir, "cache") }
const run = (...args) => new Promise(resolve => {
  const c = spawn(process.execPath, [join(pkg, "bin", "mosaik-mcp.js"), ...args], { env, stdio: ["ignore", "pipe", "pipe"] })
  let out = "", err = ""
  c.stdout.on("data", d => (out += d))
  c.stderr.on("data", d => (err += d))
  c.on("close", (code, signal) => resolve({ code, signal, out, err }))
})

let passed = 0, failed = 0
async function check(name, fn) {
  try { await fn(); passed++; console.log(`ok   ${name}`) } catch (e) { failed++; console.log(`FAIL ${name}\n     ${e.message}`) }
}

await check("first run: progress in MB and percent on stderr, stdout is the program's alone", async () => {
  const r = await run("hello", "world")
  assert.equal(r.code, 0, r.err)
  assert.equal(r.out, "program says: hello world\n")
  const lines = r.err.trim().split("\n")
  assert.match(lines[0], /first run of .*, getting the program for /)
  const prog = lines.filter(l => /downloading [\d.]+ of [\d.]+ MB \(\d+ %\)/.test(l))
  assert.ok(prog.length >= 3 && prog.length <= 5, `a line every quarter in a log: ${r.err}`)
  assert.match(r.err, /downloading [\d.]+ of 3\.0 MB \(100 %\)/)
  assert.match(r.err, /downloaded 3\.0 MB\n/)
  assert.match(r.err, /checked \(SHA-256\), starting it\./)
})

await check("second run: nothing downloaded, nothing said", async () => {
  const before = served
  const r = await run("again")
  assert.equal(r.out, "program says: again\n")
  assert.equal(r.err, "")
  assert.equal(served, before)
})

await check("a child terminated by SIGTERM does not report a successful exit", async () => {
  const r = await run("signal")
  assert.equal(r.code, null, r.err)
  assert.equal(r.signal, "SIGTERM")
  assert.equal(r.out, "")
})

await check("a changed program is refused, not run", async () => {
  rmSync(join(dir, "cache"), { recursive: true, force: true })
  gz = gzipSync(Buffer.concat([program, Buffer.from("x")]))
  const r = await run("x")
  assert.notEqual(r.code, 0)
  assert.equal(r.out, "")
  assert.match(r.err, /isn't the published one/)
})

await check("versions in SemVer order (rc.10 after rc.9, a release after its RCs)", async () => {
  const src = readFileSync(join(here, "npm", "bin", "mosaik-mcp.js"), "utf8")
  const body = /function newer\(a, b\) \{[\s\S]*?\n\}/.exec(src)[0]
  const newer = new Function(`${body}; return newer`)()
  const order = ["1.0.0-alpha", "1.0.0-alpha.1", "1.0.0-beta", "1.0.0-rc.2", "1.0.0-rc.9", "1.0.0-rc.10", "1.0.0", "1.0.1", "1.2.0"]
  for (let i = 0; i < order.length; i++) for (let j = 0; j < order.length; j++) {
    assert.equal(newer(order[i], order[j]), i > j, `${order[i]} vs ${order[j]}`)
  }
})

server.close()
rmSync(dir, { recursive: true, force: true })
console.log(`\n${passed} passed${failed ? `, ${failed} FAILED` : ""}`)
process.exit(failed ? 1 : 0)
