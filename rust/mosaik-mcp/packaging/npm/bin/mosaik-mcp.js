#!/usr/bin/env node
// mosaik-mcp through npx: downloads this version's binary for this computer once (from the
// project's GitHub release, checked against the SHA-256 shipped in this package), keeps it in
// the user's cache folder, then runs it with the same arguments. Nothing else is installed.
// Progress goes to stderr only: stdout belongs to the MCP client.
"use strict";
const fs = require("fs");
const os = require("os");
const path = require("path");
const https = require("https");
const zlib = require("zlib");
const crypto = require("crypto");
const { spawn } = require("child_process");

const { version } = require("../package.json");
const sums = require("../checksums.json");
// Windows on ARM runs x64 programs: no build of its own until there is one.
const native = `${process.platform}-${process.arch}`;
const platform = native === "win32-arm64" && !sums[native] ? "win32-x64" : native;
const exe = process.platform === "win32" ? "mosaik-mcp.exe" : "mosaik-mcp";
const base = process.env.MOSAIK_MCP_DOWNLOAD || `https://github.com/kota-zo/Mosaik/releases/download/mcp-v${version}`;

function cacheDir() {
  if (process.env.MOSAIK_MCP_CACHE) return process.env.MOSAIK_MCP_CACHE;
  if (process.platform === "win32") return path.join(process.env.LOCALAPPDATA || os.homedir(), "mosaik-mcp", "bin");
  if (process.platform === "darwin") return path.join(os.homedir(), "Library", "Caches", "mosaik-mcp");
  return path.join(process.env.XDG_CACHE_HOME || path.join(os.homedir(), ".cache"), "mosaik-mcp");
}

const mb = (n) => (n / 1e6).toFixed(1);

/** The download's progress on stderr (stdout belongs to the MCP client): updated in place in a
 *  terminal, a line every quarter in a client's log; MB received when the size isn't known. */
function progress(got, total, tty, last) {
  const pct = total ? Math.floor((got * 100) / total) : 0;
  const text = total ? `mosaik-mcp: downloading ${mb(got)} of ${mb(total)} MB (${pct} %)` : `mosaik-mcp: downloading ${mb(got)} MB`;
  const step = tty ? (total ? Math.floor(pct / 2) : Math.floor(got / 1e6)) : (total ? Math.floor(pct / 25) : Math.floor(got / 10e6));
  if (step === last.step) return;
  last.step = step;
  process.stderr.write(tty ? `\r${text}\x1b[K` : `${text}\n`);
}

function get(url, redirects = 5) {
  return new Promise((resolve, reject) => {
    // HTTPS only, redirects included (the checksum is checked anyway); plain HTTP on this computer
    // only (tests).
    if (!url.startsWith("https://") && !/^http:\/\/(127\.0\.0\.1|localhost)(:\d+)?\//.test(url)) return reject(new Error(`${url}: only https:// downloads`));
    const req = (url.startsWith("https://") ? https : require("http")).get(url, { headers: { "user-agent": "mosaik-mcp-npm" } }, (res) => {
      if ([301, 302, 303, 307, 308].includes(res.statusCode) && res.headers.location && redirects > 0) {
        res.resume();
        return resolve(get(new URL(res.headers.location, url).toString(), redirects - 1));
      }
      if (res.statusCode !== 200) {
        res.resume();
        return reject(new Error(`${url}: HTTP ${res.statusCode}`));
      }
      const total = Number(res.headers["content-length"]) || 0;
      const tty = !!process.stderr.isTTY;
      const parts = [];
      const last = { step: -1 };
      let got = 0;
      res.on("data", (c) => {
        parts.push(c);
        got += c.length;
        if (got > 300 * 1024 * 1024) req.destroy(new Error(`${url}: too big`));
        progress(got, total, tty, last);
      });
      res.on("end", () => {
        if (total && got < total) return reject(new Error(`${url}: cut off at ${mb(got)} of ${mb(total)} MB, try again`));
        process.stderr.write(`${tty ? "\r" : ""}mosaik-mcp: downloaded ${mb(got)} MB${tty ? "\x1b[K" : ""}\n`);
        resolve(Buffer.concat(parts));
      });
      res.on("error", reject);
    });
    req.on("error", reject);
    req.setTimeout(60000, () => req.destroy(new Error(`${url}: no answer for 60 s`)));
  });
}

/** The version of a cache folder named like ours ("0.2.0-linux-x64"), null for any other. */
function folderVersion(name) {
  const m = /^(\d+)\.(\d+)\.(\d+)([^/\\]*)-(linux|darwin|win32)-(x64|arm64)$/.exec(name);
  return m ? `${m[1]}.${m[2]}.${m[3]}${m[4]}` : null;
}

/** Whether version a comes after b (major.minor.patch, then a release after its pre-releases). */
function newer(a, b) {
  const parse = (v) => {
    const m = /^(\d+)\.(\d+)\.(\d+)(.*)$/.exec(v) || [];
    return [Number(m[1]) || 0, Number(m[2]) || 0, Number(m[3]) || 0, m[4] || ""];
  };
  const [x, y] = [parse(a), parse(b)];
  for (let i = 0; i < 3; i++) if (x[i] !== y[i]) return x[i] > y[i];
  if (x[3] === y[3]) return false;
  if (!x[3]) return true;
  if (!y[3]) return false;
  // SemVer pre-releases: dot-separated, numbers compared as numbers (rc.10 after rc.9) and
  // before words, more fields after fewer.
  const ids = (p) => p.replace(/^-/, "").split("+")[0].split(".");
  const [p, q] = [ids(x[3]), ids(y[3])];
  for (let i = 0; i < Math.max(p.length, q.length); i++) {
    if (p[i] === undefined) return false;
    if (q[i] === undefined) return true;
    if (p[i] === q[i]) continue;
    const [n, m] = [/^\d+$/.test(p[i]), /^\d+$/.test(q[i])];
    if (n && m) return Number(p[i]) > Number(q[i]);
    if (n !== m) return m;
    return p[i] > q[i];
  }
  return false;
}

const sha256 = (buf) => crypto.createHash("sha256").update(buf).digest("hex");

async function binary() {
  const dir = path.join(cacheDir(), `${version}-${platform}`);
  const file = path.join(dir, exe);
  const want = sums[platform];
  // The copy kept from an earlier run is checked again: a cut-off or changed file is fetched anew.
  if (want && fs.existsSync(file)) {
    if (sha256(fs.readFileSync(file)) === want) return file;
    fs.rmSync(file, { force: true });
  }
  if (!want) {
    throw new Error(Object.keys(sums).length
      ? `no mosaik-mcp ${version} for ${platform} (published for: ${Object.keys(sums).join(", ")}). Build it from source: https://github.com/kota-zo/Mosaik/tree/main/rust/mosaik-mcp`
      : `this mosaik-mcp ${version} package lists no published program yet (its release isn't out). Build it from source meanwhile: https://github.com/kota-zo/Mosaik/tree/main/rust/mosaik-mcp`);
  }
  process.stderr.write(`mosaik-mcp: first run of ${version}, getting the program for ${platform} (once)…\n`);
  const gz = await get(`${base}/mosaik-mcp-${version}-${platform}.gz`);
  const bin = zlib.gunzipSync(gz, { maxOutputLength: 400 * 1024 * 1024 });
  const sha = sha256(bin);
  if (sha !== want) throw new Error(`the downloaded program isn't the published one (SHA-256 ${sha}, expected ${want}): not run`);
  process.stderr.write("mosaik-mcp: checked (SHA-256), starting it.\n");
  fs.mkdirSync(dir, { recursive: true });
  const tmp = `${file}.${process.pid}.tmp`;
  const fd = fs.openSync(tmp, "w", 0o755);
  fs.writeSync(fd, bin);
  fs.fsyncSync(fd);
  fs.closeSync(fd);
  fs.renameSync(tmp, file);
  // Older versions' binaries go, except the newest of them: a background service installed with
  // it keeps its program until the new version (started now) points the service at itself. A
  // newer version is never removed (an older one run on purpose leaves it alone).
  const older = fs.readdirSync(cacheDir())
    .map((name) => ({ name, v: folderVersion(name) }))
    .filter((o) => o.v && o.name !== path.basename(dir) && newer(version, o.v))
    .sort((a, b) => (newer(a.v, b.v) ? -1 : 1));
  for (const old of older.slice(1)) {
    try {
      fs.rmSync(path.join(cacheDir(), old.name), { recursive: true, force: true });
    } catch {
      // Still running (Windows): it goes next time.
    }
  }
  return file;
}

binary().then(
  (file) => {
    const child = spawn(file, process.argv.slice(2), { stdio: "inherit", env: { ...process.env, MOSAIK_MCP_VIA_NPX: "1" } });
    child.on("error", (e) => {
      process.stderr.write(`mosaik-mcp: couldn't start ${file}: ${e.message}\n`);
      process.exit(1);
    });
    const handlers = new Map();
    for (const sig of ["SIGINT", "SIGTERM", "SIGHUP"]) {
      const forward = () => child.kill(sig);
      handlers.set(sig, forward);
      process.on(sig, forward);
    }
    child.on("exit", (code, signal) => {
      for (const [sig, forward] of handlers) process.removeListener(sig, forward);
      if (signal) process.kill(process.pid, signal);
      else process.exit(code ?? 1);
    });
  },
  (e) => {
    process.stderr.write(`mosaik-mcp: ${e.message}\n`);
    process.exit(1);
  },
);
