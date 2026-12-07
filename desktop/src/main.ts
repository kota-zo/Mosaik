import { mount } from "svelte";
import "./app.css";
import App from "./App.svelte";
import { inTauri, shell } from "./lib/engine/transport";

// The UI's errors go to the shell's log (the webview's console isn't visible there).
if (inTauri) {
  const send = (level: string, args: unknown[]) =>
    shell("ui_log", { level, message: args.map((a) => (a instanceof Error ? `${a.message}\n${a.stack}` : typeof a === "string" ? a : JSON.stringify(a))).join(" ") }).catch(() => {});
  const err = console.error.bind(console);
  const warn = console.warn.bind(console);
  console.error = (...a: unknown[]) => (send("error", a), err(...a));
  console.warn = (...a: unknown[]) => (send("warn", a), warn(...a));
  window.addEventListener("error", (e) => send("error", [e.message, e.filename + ":" + e.lineno]));
  window.addEventListener("unhandledrejection", (e) => send("error", ["unhandled", e.reason]));
}

const app = mount(App, { target: document.getElementById("app")! });

export default app;
