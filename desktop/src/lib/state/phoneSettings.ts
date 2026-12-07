// The paired phone's settings, taken on this computer (offered when the phone is connected,
// and in its card): the engine applies its own (ghost mode, Snapchat's automatic saving, Labs),
// the app's come back here (theme, Snaps in "All", Labs networks, language).

import { api } from "../engine/models";
import { parse } from "../engine/transport";
import { LANGS, lang, setLang } from "../i18n";
import { app } from "./app.svelte";

export async function takePhoneSettings(): Promise<void> {
  const r = parse<any>(await api.linkImportSettings(), {});
  const a = r.app ?? {};
  if (a.theme === "system" || a.theme === "dark" || a.theme === "light") app.prefs.theme = a.theme === "system" ? "auto" : a.theme;
  if (typeof a.snaps_in_all === "boolean") app.prefs.snapsInAll = a.snaps_in_all;
  if (typeof a.experimental_networks === "boolean") app.prefs.experimentalNetworks = a.experimental_networks;
  if (typeof a.mosaik_everywhere === "boolean") app.prefs.mosaikEverywhere = a.mosaik_everywhere;
  app.savePrefs();
  // The language last: changing it reloads the window.
  if (a.language && a.language !== lang && LANGS.some((l) => l.id === a.language)) setLang(a.language);
}
