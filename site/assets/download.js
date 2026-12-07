// The newest published Mosaik APK, asked from GitHub's releases. Drafts are never public, so a
// version being tested is not offered until it is published.
async function mosaikLatest() {
  try {
    const cached = sessionStorage.getItem("mosaik-apk");
    if (cached) return JSON.parse(cached);
  } catch (_) {}
  try {
    const r = await fetch("https://api.github.com/repos/kota-zo/Mosaik/releases?per_page=20", {
      headers: { Accept: "application/vnd.github+json" },
    });
    if (!r.ok) return null;
    for (const rel of await r.json()) {
      if (rel.draft) continue;
      const apk = (rel.assets || []).find(a => a.name.endsWith(".apk"));
      if (!apk) continue;
      const found = {
        url: apk.browser_download_url,
        version: (rel.tag_name || "").replace(/^v/, ""),
        size: (apk.size / 1048576).toFixed(0),
      };
      try { sessionStorage.setItem("mosaik-apk", JSON.stringify(found)); } catch (_) {}
      return found;
    }
  } catch (_) {}
  return null;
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
