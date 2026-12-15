<script lang="ts">
  import { personalise, pro } from "../../state/pro.svelte";
  import { api, roomInfo, type Caps, type Member, type Message, type Room } from "../../engine/models";
  import { parse } from "../../engine/transport";
  import Avatar from "../../ui/Avatar.svelte";
  import { networkName } from "../../engine/networks";
  import { inTauri, pickFiles, tempFile } from "../../engine/transport";
  import { t } from "../../i18n";
  import { app } from "../../state/app.svelte";
  import { toast } from "../../state/toast.svelte";
  import { previewOf } from "../../util/preview";
  import { block, formatsOf, link, list, quote, wrap, type Edit } from "../../util/format";
  import EmojiPicker from "../../ui/EmojiPicker.svelte";
  import { openMenu, type MenuItem } from "../../ui/menu.svelte";
  import { cancelVoice, startVoice, type VoiceRecording } from "./voice";
  import Plus from "phosphor-svelte/lib/Plus";
  import Smiley from "phosphor-svelte/lib/Smiley";
  import ArrowUp from "phosphor-svelte/lib/ArrowUp";
  import Microphone from "phosphor-svelte/lib/Microphone";
  import X from "phosphor-svelte/lib/X";
  import Stop from "phosphor-svelte/lib/Stop";
  import Trash from "phosphor-svelte/lib/Trash";

  let {
    roomId,
    network,
    room = null,
    caps = {},
    replyTo = $bindable(null),
    editing = $bindable(null),
    canSend = true,
    onsent,
  }: {
    roomId: string;
    network: string;
    room?: Room | null;
    caps?: Caps;
    replyTo?: Message | null;
    editing?: Message | null;
    canSend?: boolean;
    onsent?: () => void;
  } = $props();

  let text = $state("");
  let area = $state<HTMLTextAreaElement>();
  let emoji = $state(false);
  let sending = $state(false);
  let typingTimer: ReturnType<typeof setTimeout> | null = null;
  let draftTimer: ReturnType<typeof setTimeout> | null = null;
  let voice = $state<VoiceRecording | null>(null);
  let voiceSecs = $state(0);

  // The chat's draft, kept by the engine.
  $effect(() => {
    const id = roomId;
    api.draft(id).then((d) => {
      if (d && !text) text = d;
      queueMicrotask(grow);
    });
    return () => {
      if (draftTimer) clearTimeout(draftTimer);
    };
  });

  $effect(() => {
    if (editing) {
      text = editing.content?.caption ?? editing.content?.body ?? "";
      area?.focus();
      queueMicrotask(grow);
    }
  });
  $effect(() => {
    if (replyTo) area?.focus();
  });

  export function focus() {
    area?.focus();
  }

  export function insert(s: string) {
    text += s;
    area?.focus();
    queueMicrotask(grow);
  }

  function grow() {
    if (!area) return;
    area.style.height = "auto";
    area.style.height = Math.min(area.scrollHeight, 180) + "px";
  }

  function oninput() {
    grow();
    caret = area?.selectionStart ?? text.length;
    if (!typingTimer) api.setTyping(roomId, true).catch(() => {});
    if (typingTimer) clearTimeout(typingTimer);
    typingTimer = setTimeout(() => {
      typingTimer = null;
      api.setTyping(roomId, false).catch(() => {});
    }, 4000);
    if (draftTimer) clearTimeout(draftTimer);
    draftTimer = setTimeout(() => api.setDraft(roomId, text).catch(() => {}), 600);
  }

  async function send() {
    const body = text.trim();
    if (!body || sending) return;
    sending = true;
    try {
      if (editing) {
        await api.edit(roomId, editing.id, body);
        editing = null;
      } else if (network === "discord" && !replyTo && typedCommand(body)) {
        // A bot's command: run, not sent as text.
        const [c, args] = typedCommand(body)!;
        await api.discordRunCommand(roomId, c.id, args);
      } else {
        const used = mentions.filter((x) => body.includes("@" + x.name));
        if (used.length) await api.sendTextMentions(roomId, body, replyTo?.id ?? "", JSON.stringify(used.map((x) => ({ user_id: x.user_id, name: x.name }))));
        else await api.sendText(roomId, body, replyTo?.id ?? "");
        replyTo = null;
      }
      mentions = [];
      text = "";
      api.setDraft(roomId, "").catch(() => {});
      if (typingTimer) {
        clearTimeout(typingTimer);
        typingTimer = null;
        api.setTyping(roomId, false).catch(() => {});
      }
      queueMicrotask(grow);
      onsent?.();
    } catch (e) {
      app.run(() => Promise.reject(e));
    } finally {
      sending = false;
      area?.focus();
    }
  }

  // The formatting bar: shown while text is selected, with what this network formats.
  let selStart = $state(0);
  let selEnd = $state(0);
  const formats = $derived(formatsOf(network));
  function trackSelection() {
    selStart = area?.selectionStart ?? 0;
    selEnd = area?.selectionEnd ?? 0;
  }
  function format(kind: string) {
    if (!area || !formats.has(kind)) return;
    const [s, e] = [area.selectionStart, area.selectionEnd];
    if (s === e) return;
    const r: Edit =
      kind === "bold" ? wrap(text, s, e, "*")
      : kind === "italic" ? wrap(text, s, e, "_")
      : kind === "strike" ? wrap(text, s, e, "~")
      : kind === "code" ? wrap(text, s, e, "`")
      : kind === "spoiler" ? wrap(text, s, e, "||")
      : kind === "block" ? block(text, s, e)
      : kind === "quote" ? quote(text, s, e)
      : kind === "bullets" ? list(text, s, e, false)
      : kind === "numbers" ? list(text, s, e, true)
      : link(text, s, e);
    text = r.text;
    queueMicrotask(() => {
      area?.focus();
      area?.setSelectionRange(r.start, r.end);
      trackSelection();
    });
  }
  const formatButtons: { kind: string; label: string; title: string; cls?: string }[] = [
    { kind: "bold", label: "B", title: t("Bold"), cls: "fb" },
    { kind: "italic", label: "I", title: t("Italic"), cls: "fi" },
    { kind: "strike", label: "S", title: t("Strikethrough"), cls: "fs" },
    { kind: "code", label: "</>", title: t("Code"), cls: "fm" },
    { kind: "block", label: "{ }", title: t("Code block"), cls: "fm" },
    { kind: "quote", label: "❝", title: t("Quote") },
    { kind: "bullets", label: "•", title: t("Bulleted list") },
    { kind: "numbers", label: "1.", title: t("Numbered list") },
    { kind: "link", label: "🔗", title: t("Link") },
    { kind: "spoiler", label: "▒", title: t("Spoiler") },
  ];

  function keydown(e: KeyboardEvent) {
    // Ctrl+B, Ctrl+I, Ctrl+Shift+X, Ctrl+E, Ctrl+K: bold, italic, strike, code, link.
    if ((e.ctrlKey || e.metaKey) && !e.altKey) {
      const key = e.key.toLowerCase();
      const kind = key === "b" ? "bold" : key === "i" ? "italic" : key === "x" && e.shiftKey ? "strike" : key === "e" ? "code" : key === "k" ? "link" : "";
      if (kind && formats.has(kind) && area && area.selectionStart !== area.selectionEnd) {
        e.preventDefault();
        format(kind);
        return;
      }
    }
    if (suggestions.length) {
      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        e.preventDefault();
        pick = (pick + (e.key === "ArrowDown" ? 1 : suggestions.length - 1)) % suggestions.length;
        return;
      }
      if (e.key === "Tab" || (e.key === "Enter" && !e.shiftKey)) {
        e.preventDefault();
        suggestions[pick]?.choose();
        return;
      }
      if (e.key === "Escape") {
        e.preventDefault();
        dismissed = text;
        return;
      }
    }
    if (e.key === "Enter" && !e.shiftKey && !e.isComposing && (app.prefs.enterSends || e.ctrlKey || e.metaKey)) {
      e.preventDefault();
      send();
    } else if (e.key === "Escape") {
      if (editing) {
        editing = null;
        text = "";
      } else if (replyTo) replyTo = null;
    } else if (e.key === "ArrowUp" && !text) {
      // Edit the last message sent, as in most desktop chat apps.
      dispatchEvent(new CustomEvent("mosaik-edit-last"));
    }
  }

  export async function sendFiles(paths: string[]) {
    // A chat that takes no files (or only photos and videos): nothing else goes.
    const media = /\.(jpe?g|png|webp|heic|gif|mp4|mov|webm|m4v|3gp)$/i;
    if (!caps.send_file) paths = caps.send_media ? paths.filter((p) => media.test(p)) : [];
    if (!paths.length) {
      toast(t("Not supported yet"), "error");
      return;
    }
    for (const p of paths) {
      // A GIF goes as one (it loops in the chat), except on WhatsApp, which wants it as a video.
      if (/\.gif$/i.test(p) && network !== "whatsapp" && network !== "snapchat") await app.run(() => api.sendGif(roomId, p, 0));
      else await app.run(() => api.sendFile(roomId, p, ""));
    }
    onsent?.();
  }

  async function attach() {
    if (!inTauri) return;
    // Photos and videos only where the chat takes no other file.
    const paths = caps.send_file
      ? await pickFiles({ multiple: true })
      : await pickFiles({ multiple: true, name: t("Photo or video"), extensions: ["jpg", "jpeg", "png", "webp", "heic", "gif", "mp4", "mov", "webm", "m4v", "3gp"] });
    if (paths.length) await sendFiles(paths);
  }

  async function paste(e: ClipboardEvent) {
    const items = [...(e.clipboardData?.items ?? [])].filter((i) => i.kind === "file");
    if (!items.length || (!caps.send_media && !caps.send_file)) return;
    e.preventDefault();
    for (const it of items) {
      const f = it.getAsFile();
      if (!f) continue;
      const ext = f.type.split("/")[1] || "bin";
      const path = await tempFile(f.name || `pasted.${ext}`, f);
      await app.run(() => api.sendFile(roomId, path, ""));
    }
    onsent?.();
  }

  function more(e: MouseEvent) {
    const items: MenuItem[] = [];
    if (caps.send_file) items.push({ label: t("Photo, video or file"), action: attach });
    else if (caps.send_media) items.push({ label: t("Photo or video"), action: attach });
    if (network === "snapchat" && caps.send_snap) items.push({ label: t("Send a Snap"), action: () => (app.modal = { name: "send-snap", arg: { roomId } }) });
    if (caps.location) items.push({ label: t("Location"), action: () => (app.modal = { name: "location", arg: { roomId } }) });
    if (caps.contact) items.push({ label: t("Contact"), action: () => (app.modal = { name: "contact", arg: { roomId } }) });
    if (caps.view_once) items.push({ label: t("View once photo or video"), action: () => (app.modal = { name: "send-view-once", arg: { roomId } }) });
    if (network === "discord" && caps.send_sticker) items.push({ label: t("Discord stickers"), action: () => (app.modal = { name: "dc-stickers", arg: { roomId } }) });
    // Only where the chat takes them (Telegram: groups and channels; Messenger: chats that
    // aren't end-to-end encrypted; Signal: one-to-one chats).
    if (caps.polls) items.push({ label: t("Poll"), action: () => (app.modal = { name: "poll", arg: { roomId, network, limits: caps.poll ?? {} } }) });
    if (caps.events) items.push({ label: t("Event"), action: () => (app.modal = { name: "wa-create", arg: { roomId, kind: "event" } }) });
    if (caps.group_invite) items.push({ label: t("Invite to a group"), action: () => (app.modal = { name: "wa-create", arg: { roomId, kind: "invite" } }) });
    items.push({ separator: true, label: "" });
    items.push({ label: t("Schedule message"), action: () => (app.modal = { name: "schedule", arg: { roomId, text } }) });
    items.push({ label: t("Scheduled messages"), action: () => (app.modal = { name: "scheduled", arg: { roomId } }) });
    items.push({ label: t("Sticker packs"), action: () => (app.modal = { name: "stickers", arg: { roomId } }) });
    openMenu(e, items);
  }

  // ---- Suggestions above the field: Discord's commands after "/", people after "@" ----

  type Command = { id: string; name: string; description: string; app_name: string; options: any[] };
  let commands = $state<Command[] | null>(null);
  let commandsFor = "";
  let members = $state<Member[] | null>(null);
  let membersFor = "";
  /** People mentioned in the draft (picked from the list), sent with it. */
  let mentions = $state<{ user_id: string; name: string }[]>([]);
  let pick = $state(0);
  let dismissed = $state("");
  let caret = $state(0);

  function typedCommand(draft: string): [Command, string] | null {
    if (!draft.startsWith("/") || !commands) return null;
    const name = draft.slice(1).split(/[ \n]/)[0];
    const c = commands.find((x) => x.name === name);
    return c ? [c, draft.slice(1 + name.length).trim()] : null;
  }

  /** The "@word" being typed before the caret, if any. */
  let mentionQuery = $derived.by(() => {
    if (!room || room.is_dm) return null;
    const before = text.slice(0, caret);
    const mm = /(^|\s)@([\p{L}\p{N}_.-]{0,30})$/u.exec(before);
    return mm ? { q: mm[2].toLowerCase(), at: before.length - mm[2].length - 1 } : null;
  });

  $effect(() => {
    if (network === "discord" && text.startsWith("/") && commandsFor !== roomId) {
      commandsFor = roomId;
      commands = null;
      api.discordCommands(roomId).then((s) => (commands = parse<Command[]>(s, []))).catch(() => (commands = []));
    }
    if (mentionQuery && membersFor !== roomId) {
      membersFor = roomId;
      roomInfo(roomId).then((i) => (members = i?.members ?? [])).catch(() => (members = []));
    }
  });

  type Suggestion = { key: string; title: string; sub: string; avatar?: string; choose: () => void };
  let suggestions = $derived.by((): Suggestion[] => {
    if (dismissed === text) return [];
    // Quick replies ("/" and their shortcut), then Discord's commands.
    const quick: Suggestion[] = pro.matching(text).map((r) => ({
      key: "qr:" + r.shortcut,
      title: "/" + r.shortcut,
      sub: r.text.replace(/\s+/g, " ").slice(0, 90),
      choose: () => setText(personalise(r.text, room?.name ?? "")),
    }));
    if (network === "discord" && text.startsWith("/") && !text.includes(" ") && commands) {
      const q = text.slice(1).toLowerCase();
      return quick.concat(commands
        .filter((c) => c.name.toLowerCase().startsWith(q))
        .slice(0, 8)
        .map((c) => ({ key: c.id, title: "/" + c.name, sub: [c.app_name, c.description].filter(Boolean).join(" · "), choose: () => setText("/" + c.name + " ") })));
    }
    if (quick.length) return quick;
    const mq = mentionQuery;
    if (mq && members) {
      return members
        .filter((p) => (p.name || p.id).toLowerCase().includes(mq.q))
        .slice(0, 8)
        .map((p) => ({
          key: p.id,
          title: p.name || p.id,
          sub: p.role ?? "",
          avatar: p.avatar,
          choose: () => {
            const name = p.name || p.id;
            text = text.slice(0, mq.at) + "@" + name + " " + text.slice(caret);
            mentions = [...mentions.filter((x) => x.user_id !== p.id), { user_id: p.id, name }];
            caret = mq.at + name.length + 2;
            queueMicrotask(() => {
              area?.focus();
              area?.setSelectionRange(caret, caret);
              grow();
            });
          },
        }));
    }
    return [];
  });
  $effect(() => {
    suggestions.length;
    pick = 0;
  });

  /** The options of the command being typed ("/cmd …"), shown as a hint. */
  let commandHint = $derived.by(() => {
    const tc = network === "discord" && text.includes(" ") ? typedCommand(text) : null;
    if (!tc) return null;
    let opts: any[] = tc[0].options ?? [];
    let path = "/" + tc[0].name;
    let rest = tc[1];
    for (;;) {
      const word = rest.split(" ")[0];
      const sub = opts.find((o) => (o.type === 1 || o.type === 2) && o.name.toLowerCase() === word.toLowerCase() && rest.includes(" "));
      if (!sub) break;
      path += " " + sub.name;
      opts = sub.options ?? [];
      rest = rest.slice(rest.indexOf(" ") + 1).trimStart();
    }
    return opts.length ? { path, opts } : null;
  });

  function setText(v: string) {
    text = v;
    caret = v.length;
    queueMicrotask(() => {
      area?.focus();
      grow();
    });
  }

  let placeholder = $derived.by(() => {
    if (!canSend) return t("Not supported yet");
    if (network === "snapchat") return t("Send a Chat");
    if (network === "discord" && room?.server) return t("Message #%1", room.channel || room.name.split(" · ")[0].replace(/^#/, ""));
    return t("Message on %1", networkName(network));
  });

  async function recordVoice() {
    try {
      voice = await startVoice();
      voiceSecs = 0;
      const tick = setInterval(() => {
        if (!voice) clearInterval(tick);
        else voiceSecs = Math.floor((Date.now() - voice.started) / 1000);
      }, 250);
    } catch (e) {
      app.run(() => Promise.reject(e));
    }
  }

  async function stopVoice(sendIt: boolean) {
    const v = voice;
    voice = null;
    if (!v) return;
    if (!sendIt) {
      await cancelVoice().catch(() => {});
      return;
    }
    const r = await v.stop();
    if (r.durationMs < 800) {
      app.run(() => Promise.reject(t("Voice message too short")));
      return;
    }
    await app.run(() => api.sendVoice(roomId, r.path, r.durationMs, JSON.stringify(r.waveform)));
    onsent?.();
  }
</script>

<div class="composer-wrap">
  {#if replyTo || editing}
    <div class="context glass">
      <span class="bar"></span>
      <div class="ctx-text">
        <b>{editing ? t("Editing") : t("Replying to %1", replyTo!.mine ? t("You") : replyTo!.sender_name)}</b>
        <span class="ellipsis">{previewOf((editing ?? replyTo)!)}</span>
      </div>
      <button
        class="icon-btn"
        aria-label={t("Cancel")}
        onclick={() => {
          if (editing) text = "";
          editing = null;
          replyTo = null;
        }}><X size={14} /></button
      >
    </div>
  {/if}

  {#if suggestions.length}
    <div class="suggest glass">
      {#each suggestions as sg, i (sg.key)}
        <button class="sg" class:on={i === pick} onmousedown={(e) => (e.preventDefault(), sg.choose())} onmouseenter={() => (pick = i)}>
          {#if sg.avatar !== undefined}<Avatar name={sg.title} src={sg.avatar} size={24} />{/if}
          <span class="sg-t">{sg.title}</span>
          {#if sg.sub}<span class="sg-s ellipsis">{sg.sub}</span>{/if}
        </button>
      {/each}
    </div>
  {:else if commandHint}
    <div class="suggest glass hint">
      <b>{commandHint.path}</b>
      {#each commandHint.opts as o}
        <span class="ellipsis">{o.name}{o.type === 1 || o.type === 2 ? " …" : ":"}{o.required ? " *" : ""} <span class="dim">{o.description}</span></span>
      {/each}
    </div>
  {/if}

  {#if formats.size && selEnd > selStart && !voice}
    <div class="fmt glass" role="toolbar" aria-label={t("Formatting")}>
      {#each formatButtons.filter((b) => formats.has(b.kind)) as b (b.kind)}
        <button class="fmt-b {b.cls ?? ''}" title={b.title} aria-label={b.title} onmousedown={(e) => (e.preventDefault(), format(b.kind))}>{b.label}</button>
      {/each}
    </div>
  {/if}

  <div class="composer">
    {#if voice}
      <button class="circle glass danger" aria-label={t("Delete")} onclick={() => stopVoice(false)}><Trash size={18} /></button>
      <div class="field-wrap glass recording">
        <span class="rec-dot"></span>
        <span>{t("Recording…")} {Math.floor(voiceSecs / 60)}:{String(voiceSecs % 60).padStart(2, "0")}</span>
      </div>
      <button class="circle send" aria-label={t("Send")} onclick={() => stopVoice(true)}><ArrowUp size={18} weight="bold" /></button>
    {:else}
      <button class="circle glass" aria-label={t("Attach a file")} title={t("Attach a file")} onclick={more}><Plus size={18} /></button>
      <div class="field-wrap glass">
        <textarea
          bind:this={area}
          bind:value={text}
          rows="1"
          {placeholder}
          disabled={!canSend}
          {oninput}
          onkeydown={keydown}
          onkeyup={() => ((caret = area?.selectionStart ?? text.length), trackSelection())}
          onclick={() => ((caret = area?.selectionStart ?? text.length), trackSelection())}
          onselect={trackSelection}
          onmouseup={trackSelection}
          onblur={() => (selEnd = selStart)}
          onpaste={paste}
          spellcheck="true"
        ></textarea>
        <button class="inner" aria-label={t("Emoji")} title={t("Emoji")} onclick={() => (emoji = !emoji)}><Smiley size={20} /></button>
      </div>
      {#if text.trim()}
        <button class="circle send" aria-label={t("Send")} title={t("Send")} disabled={sending} onclick={send}><ArrowUp size={18} weight="bold" /></button>
      {:else if caps.send_voice}
        <button class="circle glass" aria-label={t("Record a voice message")} title={t("Record a voice message")} onclick={recordVoice}><Microphone size={18} /></button>
      {/if}
    {/if}
    {#if emoji}
      <EmojiPicker onpick={(e) => insert(e)} onclose={() => (emoji = false)} />
    {/if}
  </div>
</div>

<style>
  .suggest {
    position: absolute;
    bottom: calc(100% - 4px);
    left: 58px;
    right: 58px;
    max-height: 300px;
    overflow-y: auto;
    border-radius: 16px;
    padding: 6px;
    display: flex;
    flex-direction: column;
    z-index: 5;
    background: color-mix(in srgb, var(--card) 96%, transparent);
  }
  .suggest.hint {
    padding: 10px 14px;
    gap: 3px;
    font-size: 12.5px;
  }
  .suggest.hint b {
    color: var(--blue);
  }
  .sg {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 6px 10px;
    border-radius: 10px;
    text-align: left;
    min-width: 0;
  }
  .sg.on {
    background: var(--hover);
  }
  .sg-t {
    font-weight: 600;
    white-space: nowrap;
  }
  .sg-s {
    color: var(--text-2);
    font-size: 12px;
    min-width: 0;
  }
  .fmt {
    display: flex;
    gap: 2px;
    align-self: flex-start;
    margin: 0 0 6px 44px;
    padding: 3px;
    border-radius: 12px;
  }
  .fmt-b {
    min-width: 30px;
    height: 28px;
    padding: 0 8px;
    border: 0;
    border-radius: 8px;
    background: transparent;
    color: inherit;
    font-size: 13px;
    cursor: pointer;
  }
  .fmt-b:hover {
    background: var(--hover, rgba(127, 127, 127, 0.15));
  }
  .fb {
    font-weight: 700;
  }
  .fi {
    font-style: italic;
  }
  .fs {
    text-decoration: line-through;
  }
  .fm {
    font-family: ui-monospace, monospace;
  }
  .composer-wrap {
    padding: 8px clamp(10px, 2.5%, 24px) 16px;
    position: relative;
  }
  .composer {
    display: flex;
    align-items: flex-end;
    gap: 8px;
    position: relative;
  }
  .circle {
    width: 44px;
    height: 44px;
    border-radius: 50%;
    display: flex;
    align-items: center;
    justify-content: center;
    flex: none;
    color: var(--text-2);
    background: var(--glass-strong);
  }
  .circle:hover {
    color: var(--text);
  }
  .circle.send {
    background: linear-gradient(165deg, transparent, rgb(0 0 0 / 13%)), var(--blue);
    color: #fff;
    box-shadow: inset 0 1px 0 rgb(255 255 255 / 25%), 0 3px 9px color-mix(in srgb, var(--blue) 24%, transparent);
  }
  .circle.danger {
    color: var(--red);
  }
  .field-wrap {
    flex: 1;
    display: flex;
    align-items: flex-end;
    min-width: 0;
    border-radius: 23px;
    background: linear-gradient(var(--glass-highlight), transparent), var(--glass-strong);
    min-height: 44px;
    padding-inline-end: 4px;
  }
  .field-wrap:focus-within {
    border-color: color-mix(in srgb, var(--blue) 45%, transparent);
    box-shadow: 0 0 0 3px color-mix(in srgb, var(--blue) 10%, transparent), var(--shadow-soft);
  }
  .field-wrap.recording {
    align-items: center;
    gap: 8px;
    padding: 0 14px;
    color: var(--red);
    font-variant-numeric: tabular-nums;
  }
  .rec-dot {
    width: 9px;
    height: 9px;
    border-radius: 50%;
    background: var(--red);
    animation: blink 1s infinite;
  }
  @keyframes blink {
    50% {
      opacity: 0.25;
    }
  }
  textarea {
    flex: 1;
    resize: none;
    border: none;
    outline: none;
    background: none;
    min-width: 0;
    padding: 11px 4px 11px 16px;
    font-size: 15px;
    line-height: 20px;
    max-height: 180px;
    color: var(--text);
  }
  textarea::placeholder {
    color: color-mix(in srgb, var(--text) 58%, transparent);
    opacity: 1;
  }
  .inner {
    width: 34px;
    height: 42px;
    display: flex;
    align-items: center;
    justify-content: center;
    color: var(--text-2);
    flex: none;
  }
  .inner:hover {
    color: var(--text);
  }
  .context {
    display: flex;
    align-items: center;
    gap: 8px;
    margin: 0 44px 6px;
    padding: 6px 6px 6px 10px;
    border-radius: 12px;
    background: var(--glass-strong);
    font-size: 12.5px;
  }
  .bar {
    width: 3px;
    align-self: stretch;
    border-radius: 2px;
    background: var(--blue);
  }
  .ctx-text {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
  }
  .ctx-text b {
    color: var(--blue);
    font-weight: 600;
  }
</style>
