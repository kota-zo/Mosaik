// Mosaik's newest published downloads, asked once from GitHub's releases (one request per visit,
// kept for the session). Drafts are never public, so a version being tested is not offered
// until it is published.
let releasesAsked = null;
function mosaikReleases() {
  return releasesAsked || (releasesAsked = fetch("https://api.github.com/repos/kota-zo/Mosaik/releases?per_page=20", {
    headers: { Accept: "application/vnd.github+json" },
  }).then(r => (r.ok ? r.json() : [])).catch(() => []));
}

function remembered(key, find) {
  return (async () => {
    try {
      const cached = sessionStorage.getItem(key);
      if (cached) return JSON.parse(cached);
    } catch (_) {}
    for (const rel of await mosaikReleases()) {
      if (rel.draft) continue;
      const found = find(rel);
      if (!found) continue;
      try { sessionStorage.setItem(key, JSON.stringify(found)); } catch (_) {}
      return found;
    }
    return null;
  })();
}

// A file's own version, from its name (mosaik-1.0.0-beta.4.apk, Mosaik_0.2.0_x64-setup.exe):
// one release may carry both apps, each with its version. Else the release's tag.
function fileVersion(name, rel) {
  const m = /^mosaik[-_]v?(\d+\.\d+\.\d+(?:-[0-9A-Za-z.]+?)?)(?:[-_.](?:\d+\.)?(?:x86_64|amd64|x64|arm64|aarch64)|\.apk$|[-_](?:\d+\.)?x86_64)/i.exec(name);
  return m ? m[1] : (rel.tag_name || "").replace(/^v/, "");
}

// The newest published APK.
function mosaikLatest() {
  return remembered("mosaik-apk", rel => {
    const apk = (rel.assets || []).find(a => a.name.endsWith(".apk"));
    return apk && { url: apk.browser_download_url, version: fileVersion(apk.name, rel), size: (apk.size / 1048576).toFixed(0) };
  });
}

// The newest published desktop app: Windows installer, Linux AppImage. Taken from a release that
// has both: an APK's release may carry some of the desktop files only (beta 4 had Linux's but
// not Windows'), which made Windows look "coming soon". Else one that has either.
function mosaikDesktop() {
  const pick = (both) => (rel) => {
    const assets = rel.assets || [];
    const win = assets.find(a => a.name.endsWith("-setup.exe"));
    const linux = assets.find(a => a.name.endsWith(".AppImage"));
    const mb = a => a && (a.size / 1048576).toFixed(0);
    return (both ? win && linux : win || linux) && {
      win: win && win.browser_download_url, winSize: mb(win),
      linux: linux && linux.browser_download_url, linuxSize: mb(linux),
      version: fileVersion((win || linux).name, rel), page: rel.html_url,
    };
  };
  return remembered("mosaik-desktop-3", pick(true)).then(d => d || remembered("mosaik-desktop-3b", pick(false)));
}

// The visitor's system: android, ios, mac, windows or linux (Android when unsure: a Chromebook
// runs Android apps).
function mosaikPlatform() {
  const ua = navigator.userAgent || "";
  const p = (navigator.userAgentData && navigator.userAgentData.platform) || navigator.platform || "";
  if (/Android/i.test(ua)) return "android";
  if (/iPhone|iPad|iPod/.test(ua) || (/Mac/.test(p) && navigator.maxTouchPoints > 1)) return "ios";
  if (/Mac/i.test(p) || /Macintosh/.test(ua)) return "mac";
  if (/Win/i.test(p) || /Windows/.test(ua)) return "windows";
  if (/CrOS|Chrome OS/.test(ua + p)) return "android";
  if (/Linux|X11/i.test(p + ua)) return "linux";
  return "android";
}

// What the main button offers here: the desktop app on Windows and Linux once it is published
// (the APK until then), "coming soon" on an iPhone or a Mac.
async function mosaikFor() {
  const os = mosaikPlatform();
  if (os === "ios" || os === "mac") return { os, soon: true };
  const [apk, desk] = await Promise.all([mosaikLatest(), mosaikDesktop()]);
  if (os === "windows" && desk && desk.win) return { os, url: desk.win, version: desk.version, size: desk.winSize, apk, desk };
  if (os === "linux" && desk && desk.linux) return { os, url: desk.linux, version: desk.version, size: desk.linuxSize, apk, desk };
  return { os: "android", url: apk && apk.url, version: apk && apk.version, size: apk && apk.size, apk, desk };
}

// The download boxes: the button, its note and the version, for this system.
document.addEventListener("DOMContentLoaded", async () => {
  const boxes = document.querySelectorAll(".download");
  if (!boxes.length) return;
  const os = mosaikPlatform();
  const apple = os === "ios" || os === "mac";
  boxes.forEach(b => {
    const l = b.querySelector("[data-label]");
    if (l) l.textContent = apple ? "" : (b.dataset.loading || "");
    if (!apple) return;
    // Nothing to download here yet: the button says so, the note says where Mosaik already is.
    const a = b.querySelector("[data-apk]");
    a.removeAttribute("href");
    a.setAttribute("aria-disabled", "true");
    b.querySelector("[data-main]").textContent = b.dataset[os === "ios" ? "soonIos" : "soonMac"];
    b.querySelector("[data-note]").textContent = b.dataset.noteApple;
  });
  // The header's download button would give an iPhone an APK.
  if (apple) document.querySelectorAll(".get").forEach(g => { g.style.display = "none"; });
  const f = await mosaikFor();
  setPlatforms(apple ? "apple" : f.os, f.apk, f.desk);
  if (apple) return;
  boxes.forEach(b => {
    const label = b.querySelector("[data-label]");
    if (f.os !== "android") {
      b.querySelector("[data-main]").textContent = b.dataset[f.os === "windows" ? "dlWindows" : "dlLinux"];
      b.querySelector("[data-note]").textContent = b.dataset[f.os === "windows" ? "noteWindows" : "noteLinux"];
    }
    if (!f.url) { if (label) label.textContent = ""; return; }
    b.querySelector("[data-apk]").href = f.url;
    if (label) label.textContent = (b.dataset.version || "").replace("{v}", f.version).replace("{size}", f.size);
  });
});

// "Other platforms" under the main button: every system but the visitor's own; until a desktop
// app is published, Windows and Linux say "soon" instead of their formats.
function setPlatforms(current, apk, desk) {
  document.querySelectorAll(".platforms").forEach((l) => {
    l.dataset.current = current;
    const link = (os) => l.querySelector('[data-os="' + os + '"] a');
    const android = link("android");
    if (android && apk) android.href = apk.url;
    ["windows", "linux"].forEach((os) => {
      const a = link(os);
      if (!a) return;
      const url = desk && (os === "windows" ? desk.win : desk.linux);
      if (url) { a.href = url; return; }
      a.removeAttribute("href");
      a.setAttribute("aria-disabled", "true");
      a.classList.add("off");
      const small = a.querySelector("small");
      if (small) small.textContent = l.dataset.soon || "";
    });
    const all = l.querySelector(".all a");
    if (all && desk && desk.page && current !== "android") all.href = desk.page;
  });
}

// The list closes on a click elsewhere, or Escape.
document.addEventListener("DOMContentLoaded", () => {
  const lists = document.querySelectorAll(".platforms");
  if (!lists.length) return;
  document.addEventListener("click", (ev) => {
    lists.forEach((l) => { if (l.open && !l.contains(ev.target)) l.open = false; });
  });
  document.addEventListener("keydown", (ev) => {
    if (ev.key === "Escape") lists.forEach((l) => { if (l.open) { l.open = false; l.querySelector("summary").focus(); } });
  });
});

// The computer section: until a desktop app is published, the buttons wait greyed with "very
// soon"; on Linux, the Linux button comes first; on a phone they stay small.
document.addEventListener("DOMContentLoaded", async () => {
  const box = document.querySelector(".desktop");
  if (!box) return;
  const win = box.querySelector('[data-os="windows"]');
  const linux = box.querySelector('[data-os="linux"]');
  const os = mosaikPlatform();
  if (os === "android" || os === "ios" || /Mobile/.test(navigator.userAgent)) box.classList.add("compact");
  if (os === "linux" && win && linux) {
    win.parentNode.insertBefore(linux, win);
    linux.className = "button";
    win.className = "ghost";
  }
  const d = await mosaikDesktop();
  if (!d) {
    box.classList.add("waiting");
    [win, linux].forEach((a) => { if (a) { a.removeAttribute("href"); a.setAttribute("aria-disabled", "true"); } });
    const more = box.querySelector(".more-formats");
    if (more) { more.parentNode.className = "soon"; more.parentNode.textContent = box.dataset.soon || ""; }
    return;
  }
  if (win) { if (d.win) win.href = d.win; else win.hidden = true; }
  if (linux) { if (d.linux) linux.href = d.linux; else linux.hidden = true; }
  const more = box.querySelector(".more-formats");
  if (more && d.page) more.href = d.page;
});

// ---- Anonymous counts: visits and downloads, by where the visitor came from ----
// One beacon to Mosaik's server for a visit, one for a download button: the source (the link's
// ?src= or utm_source, an ad's campaign tag, else the site that led here), the page, the system
// and the language. No cookie, no identifier; the source is kept for the visit (sessionStorage)
// so a download on the next page still counts for the ad that brought the visitor.
const MOSAIK_COUNTS = "https://mosaik.mosaik-app.workers.dev/site";
function mosaikSource() {
  try {
    const kept = sessionStorage.getItem("mosaik-src");
    if (kept) return JSON.parse(kept);
  } catch (_) {}
  const q = new URLSearchParams(location.search);
  const clean = (v, n) => String(v || "").toLowerCase().replace(/[^a-z0-9_.-]/g, "").slice(0, n);
  let src = clean(q.get("src") || q.get("utm_source") || q.get("ref"), 24);
  const c = clean(q.get("utm_campaign") || q.get("c"), 15);
  if (!src && document.referrer) {
    try {
      const host = new URL(document.referrer).hostname.replace(/^(www|old|new|m|l|lm)\./, "");
      if (host !== location.hostname) src = clean(host.replace(/\.(com|org|net|io|gg|co|fr|de|ch)$/, "").split(".").pop(), 24);
    } catch (_) {}
  }
  const s = { src: src || "direct", c };
  try { sessionStorage.setItem("mosaik-src", JSON.stringify(s)); } catch (_) {}
  return s;
}
function mosaikCount(e) {
  try {
    const s = mosaikSource();
    const parts = location.pathname.split("/").filter(Boolean).filter(x => x !== "Mosaik" && x !== "index.html");
    const body = JSON.stringify({ e, src: s.src, c: s.c, p: parts.join("-") || "home", os: mosaikPlatform(), lang: (navigator.language || "").slice(0, 12) });
    if (navigator.sendBeacon) navigator.sendBeacon(MOSAIK_COUNTS, new Blob([body], { type: "text/plain" }));
    else fetch(MOSAIK_COUNTS, { method: "POST", body, keepalive: true, mode: "no-cors" }).catch(() => {});
  } catch (_) {}
}
mosaikCount("visit");
// A download: a link to a release's file (or to the releases), however the page shows it.
document.addEventListener("click", (ev) => {
  const a = ev.target && ev.target.closest && ev.target.closest("a[href]");
  if (a && /github\.com\/[^/]+\/[^/]+\/releases(\/download\/|\/?$|\/latest|\/tag\/)/.test(a.href)) mosaikCount("download");
}, true);
