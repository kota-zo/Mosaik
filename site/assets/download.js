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

// The newest published APK.
function mosaikLatest() {
  return remembered("mosaik-apk", rel => {
    const apk = (rel.assets || []).find(a => a.name.endsWith(".apk"));
    return apk && { url: apk.browser_download_url, version: (rel.tag_name || "").replace(/^v/, ""), size: (apk.size / 1048576).toFixed(0) };
  });
}

// The newest published desktop app: Windows installer, Linux AppImage.
function mosaikDesktop() {
  return remembered("mosaik-desktop", rel => {
    const assets = rel.assets || [];
    const win = assets.find(a => a.name.endsWith("-setup.exe"));
    const linux = assets.find(a => a.name.endsWith(".AppImage"));
    return (win || linux) && { win: win && win.browser_download_url, linux: linux && linux.browser_download_url, page: rel.html_url };
  });
}

document.addEventListener("DOMContentLoaded", async () => {
  const boxes = document.querySelectorAll(".download");
  if (!boxes.length) return;
  boxes.forEach(b => { const l = b.querySelector("[data-label]"); if (l) l.textContent = b.dataset.loading || ""; });
  const apk = await mosaikLatest();
  boxes.forEach(b => {
    const label = b.querySelector("[data-label]");
    if (!apk) { if (label) label.textContent = ""; return; }
    const a = b.querySelector("[data-apk]");
    if (a) a.href = apk.url;
    if (label) label.textContent = (b.dataset.version || "").replace("{v}", apk.version).replace("{size}", apk.size);
  });
});

// The computer section: until a desktop app is published, the buttons give way to a short
// "very soon"; on Linux, the Linux button comes first.
document.addEventListener("DOMContentLoaded", async () => {
  const box = document.querySelector(".desktop");
  if (!box) return;
  const win = box.querySelector('[data-os="windows"]');
  const linux = box.querySelector('[data-os="linux"]');
  // On a phone (even held sideways) the Android button above is the one: these stay small.
  if (/Android|iPhone|iPad|Mobile/.test(navigator.userAgent)) box.classList.add("compact");
  const onLinux = /Linux/.test(navigator.platform || "") && !/Android/.test(navigator.userAgent);
  if (onLinux && win && linux) {
    win.parentNode.insertBefore(linux, win);
    linux.className = "button";
    win.className = "ghost";
  }
  const d = await mosaikDesktop();
  if (!d) {
    // The two systems stay on show, greyed, with the date to come instead of the formats.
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
