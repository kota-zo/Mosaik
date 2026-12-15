<script lang="ts">
  // A network's login, step by step as the engine leads it (bridgev2's shape): typed fields,
  // a QR code or code to show, or the network's own page in a window of its own (cookies).
  import Select from "../ui/Select.svelte";
  import { errText, saidText } from "../util/said";
  import { onDestroy, onMount } from "svelte";
  import { api, startLogin, submitLogin, waitLogin, type Flow, type LoginState } from "../engine/models";
  import { networkName } from "../engine/networks";
  import { onShellEvent, shell } from "../engine/transport";
  import { t } from "../i18n";
  import { app } from "../state/app.svelte";
  import Modal from "../ui/Modal.svelte";
  import NetworkGlyph from "../ui/NetworkGlyph.svelte";
  import QrCode from "../ui/QrCode.svelte";
  import Spinner from "../ui/Spinner.svelte";
  import CheckCircle from "phosphor-svelte/lib/CheckCircle";

  let { network, flows, onclose }: { network: string; flows: Flow[]; onclose: () => void } = $props();

  let flow = $state<Flow | null>(null);
  let login = $state<LoginState | null>(null);
  let error = $state("");
  let busy = $state(false);
  let values = $state<Record<string, string>>({});
  let webOpen = $state(false);
  let closed = false;
  let unlisten: (() => void) | null = null;

  async function begin(f: Flow) {
    flow = f;
    error = "";
    busy = true;
    try {
      const started = await startLogin(network, f.id);
      if (closed) {
        if (started.step.type !== "complete") await api.cancelLogin(started.session_id);
        return;
      }
      login = started;
      await follow();
    } catch (e) {
      error = errText(e);
    } finally {
      busy = false;
    }
  }

  /** Acts on the current step: waits where the engine waits, opens the page for cookies. */
  async function follow() {
    while (login && !closed) {
      const s = login.step;
      if (s.type === "display_and_wait") {
        try {
          login = await waitLogin(login.session_id);
        } catch (e) {
          error = errText(e);
          return;
        }
        continue;
      }
      if (s.type === "cookies") {
        await openWeb();
        return;
      }
      if (s.type === "complete") {
        app.loadNetworks();
        app.loadRooms();
      }
      if (s.type === "user_input") {
        values = Object.fromEntries((s.user_input?.fields ?? []).map((f) => [f.id, f.default_value ?? ""]));
      }
      return;
    }
  }

  async function openWeb() {
    if (!login?.step.cookies) return;
    const c = login.step.cookies;
    if (closed || webOpen) return;
    error = "";
    webOpen = true;
    unlisten ??= await onShellEvent<any>("login-web", async (p) => {
      if (closed || !login || p.session_id !== login.session_id) return;
      webOpen = false;
      if (p.cancelled) return;
      if (p.error) {
        error = p.error;
        return;
      }
      busy = true;
      try {
        login = await submitLogin(login.session_id, p.cookies);
        await follow();
      } catch (e) {
        error = errText(e);
      } finally {
        busy = false;
      }
    });
    if (closed) {
      unlisten();
      return;
    }
    await shell("login_web_open", {
      sessionId: login.session_id,
      title: t("Log in to %1", networkName(network)),
      url: c.url,
      userAgent: c.user_agent ?? null,
      waitForUrlPattern: c.wait_for_url_pattern ?? null,
      fields: c.fields.map((f) => ({ id: f.id, required: !!f.required, domain: f.sources?.[0]?.cookie_domain ?? new URL(c.url).hostname })),
      initialCookies: (c.initial_cookies ?? []).map((k) => ({ name: k.name, value: k.value, domain: k.domain })),
    }).catch((e) => {
      webOpen = false;
      error = errText(e);
    });
  }

  async function submit(e: Event) {
    e.preventDefault();
    if (!login) return;
    busy = true;
    error = "";
    try {
      login = await submitLogin(login.session_id, values);
      await follow();
    } catch (err) {
      error = errText(err);
    } finally {
      busy = false;
    }
  }

  async function retry() {
    if (!flow || busy || closed) return;
    busy = true;
    const previous = login;
    login = null;
    error = "";
    if (previous) await api.cancelLogin(previous.session_id).catch(() => {});
    if (!closed) await begin(flow);
  }

  function dispose() {
    if (closed) return;
    closed = true;
    if (login && login.step.type !== "complete") {
      api.cancelLogin(login.session_id).catch(() => {});
      shell("login_web_close", { sessionId: login.session_id }).catch(() => {});
    }
    unlisten?.();
  }

  function close() {
    dispose();
    onclose();
  }

  // One way in: straight to it.
  onMount(() => {
    if (flows.length === 1) begin(flows[0]);
  });

  onDestroy(dispose);

  const inputType = (k: string) => (k === "password" ? "password" : k === "phone_number" ? "tel" : k === "email" ? "email" : "text");
</script>

<Modal onclose={close} width={420}>
  <div class="login">
    <div class="top">
      <NetworkGlyph {network} size={44} />
      <h2>{t("Log in to %1", networkName(network))}</h2>
    </div>

    {#if !flow}
      <div class="flows">
        {#each flows as f (f.id)}
          <button class="flow" onclick={() => begin(f)}>
            <span class="fname">{t(f.name)}{#if f.recommended}<span class="rec">{t("Recommended")}</span>{/if}</span>
            <span class="fdesc">{t(f.description ?? "")}</span>
          </button>
        {/each}
      </div>
    {:else if !login && !error}
      <div class="center"><Spinner size={24} /></div>
    {:else if login}
      {@const s = login.step}
      {#if s.instructions && s.type !== "complete"}<p class="instr">{saidText({ t: s.instructions, a: s.instructions_args ?? [] })}</p>{/if}

      {#if s.type === "user_input"}
        <form onsubmit={submit}>
          {#each s.user_input?.fields ?? [] as f (f.id)}
            <label>
              <span>{t(f.name ?? f.id)}</span>
              {#if f.options?.length}
                <Select class="wide" bind:value={values[f.id]} options={f.options.map((o: string) => ({ value: o, label: o }))} />
              {:else}
                <input class="field" type={inputType(f.type)} bind:value={values[f.id]} autocomplete="off" placeholder={t(f.description ?? "")} />
              {/if}
            </label>
          {/each}
          <button class="btn primary big" type="submit" disabled={busy}>{#if busy}<Spinner size={14} />{/if}{t("Continue")}</button>
        </form>
      {:else if s.type === "display_and_wait" && !error}
        <div class="center">
          {#if s.display_and_wait?.type === "qr" && s.display_and_wait.data}
            <QrCode data={s.display_and_wait.data} size={230} />
            <span class="dim">{t("Scan this code")}</span>
          {:else if s.display_and_wait?.type === "code"}
            <div class="code">{s.display_and_wait.data}</div>
            <span class="dim">{t("Type this code")}</span>
          {:else}
            <Spinner size={24} />
          {/if}
        </div>
      {:else if s.type === "cookies"}
        <div class="center">
          {#if busy}
            <Spinner size={24} />
          {:else}
            <p class="dim">{t("A window opened with %1's own login page. Log in there; Mosaik takes it from there.", networkName(network))}</p>
            {#if !webOpen}
              <button class="btn primary" onclick={openWeb}>{t("Open the login page again")}</button>
            {:else}
              <Spinner size={20} />
            {/if}
          {/if}
        </div>
      {:else if s.type === "complete"}
        <div class="center done">
          <CheckCircle size={56} weight="fill" color="var(--green)" />
          <h3>{t("You're in!")}</h3>
          <p class="dim">{t("Your %1 chats are on their way.", networkName(network))}</p>
          <button class="btn primary big" onclick={onclose}>{t("Done")}</button>
        </div>
      {/if}
    {/if}

    {#if error}
      <p class="error">{error}</p>
      {#if !login || login.step.type === "display_and_wait"}
        <button class="btn primary" disabled={busy} onclick={retry}>{t("Retry")}</button>
      {/if}
    {/if}

    {#if login?.step.type !== "complete"}
      <div class="foot"><button class="btn" onclick={close}>{t("Cancel")}</button></div>
    {/if}
  </div>
</Modal>

<style>
  .login {
    display: flex;
    flex-direction: column;
    gap: 14px;
  }
  .top {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 10px;
    padding-top: 6px;
  }
  h2 {
    margin: 0;
    font-size: 17px;
  }
  .flows {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .flow {
    display: flex;
    flex-direction: column;
    gap: 3px;
    padding: 12px 14px;
    border-radius: 14px;
    background: var(--card);
    text-align: left;
  }
  .flow:hover {
    box-shadow: inset 0 0 0 1.5px var(--blue);
  }
  .fname {
    font-weight: 600;
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .rec {
    font-size: 10.5px;
    font-weight: 600;
    color: var(--green);
    background: color-mix(in srgb, var(--green) 15%, transparent);
    padding: 1px 7px;
    border-radius: 999px;
  }
  .fdesc {
    font-size: 12px;
    color: var(--text-2);
  }
  .instr {
    margin: 0;
    text-align: center;
    color: var(--text-2);
  }
  form {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  label {
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: 12px;
    color: var(--text-2);
  }
  label .field {
    font-size: 14px;
    padding: 9px 12px;
    color: var(--text);
  }
  .center {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 12px;
    text-align: center;
    padding: 8px 0;
  }
  .code {
    font-family: ui-monospace, "SF Mono", "JetBrains Mono", monospace;
    font-size: 30px;
    font-weight: 700;
    letter-spacing: 0.12em;
    padding: 14px 18px;
    border-radius: 14px;
    background: var(--card);
  }
  .done h3 {
    margin: 0;
  }
  .done p {
    margin: 0;
  }
  .error {
    color: var(--red);
    text-align: center;
    margin: 0;
    font-size: 12.5px;
  }
  .foot {
    display: flex;
    justify-content: center;
  }
</style>
