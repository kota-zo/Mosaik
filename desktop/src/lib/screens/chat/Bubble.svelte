<script lang="ts">
  import { app } from "../../state/app.svelte";
  import { isSticker, msgType, pollOf, type Message } from "../../engine/models";
  import { clock, fullDate, t } from "../../i18n";
  import { bigEmoji, linkify, previewOf } from "../../util/preview";
  import Avatar from "../../ui/Avatar.svelte";
  import MediaView from "./MediaView.svelte";
  import Poll from "./Poll.svelte";
  import { viewOnceOf } from "./SnapPlayer.svelte";
  import DiscordExtras from "./DiscordExtras.svelte";
  import WhatsAppCards, { inviteLinkOf, isWaCard } from "./WhatsAppCards.svelte";
  import LinkPreview, { previewsOf, tiktokShare } from "./LinkPreview.svelte";
  import { richText } from "../../util/rich";
  import { msgSaid, noticeSentence } from "../../util/said";
  import Smiley from "phosphor-svelte/lib/Smiley";
  import ArrowBendUpLeft from "phosphor-svelte/lib/ArrowBendUpLeft";
  import DotsThree from "phosphor-svelte/lib/DotsThree";
  import Checks from "phosphor-svelte/lib/Checks";
  import Check from "phosphor-svelte/lib/Check";
  import Clock from "phosphor-svelte/lib/Clock";
  import WarningCircle from "phosphor-svelte/lib/WarningCircle";
  import Star from "phosphor-svelte/lib/Star";

  let {
    msg,
    roomId,
    network = "",
    first,
    last,
    showName,
    showAvatar,
    avatar = "",
    replied,
    highlight = false,
    keepMeta = false,
    fresh = false,
    onreact,
    onreply,
    onmenu,
    onopen,
    onjump,
    onreactionclick,
  }: {
    msg: Message;
    roomId: string;
    network?: string;
    /** Came in (or was sent) while the chat is open: it slides in. */
    fresh?: boolean;
    first: boolean;
    last: boolean;
    showName: boolean;
    showAvatar: boolean;
    avatar?: string;
    replied: Message | null | undefined;
    highlight?: boolean;
    /** The meta line (time, ticks) stays visible: the latest message sent. */
    keepMeta?: boolean;
    /** Absent where the chat takes no reactions, or no replies. */
    onreact?: (m: Message, e: MouseEvent) => void;
    onreply?: (m: Message) => void;
    onmenu: (m: Message, e: MouseEvent) => void;
    onopen: (m: Message) => void;
    onjump: (id: string) => void;
    onreactionclick: (m: Message, key: string) => void;
  } = $props();
  // Without Mosaik's look everywhere, Snapchat's chat has no bubbles: a coloured line by each message, all on the left.
  let snapstyle = $derived(network === "snapchat" && !app.prefs.mosaikEverywhere);

  let type = $derived(isSticker(msg) ? "sticker" : msgType(msg));
  let body = $derived<string>(msg.content?.body ?? "");
  let vo = $derived(!!viewOnceOf(msg));
  let caption = $derived(
    !vo && (type === "m.image" || type === "m.video" || type === "m.file") && body && body !== msg.content?.filename && !/\.\w{2,4}$/.test(body) ? body : "",
  );
  let isMedia = $derived(["m.image", "m.video", "m.audio", "m.file", "m.location", "sticker"].includes(type));
  let bare = $derived(!vo && (type === "sticker" || ((type === "m.image" || type === "m.video") && !caption) || (type === "m.text" && bigEmoji(body))));
  let poll = $derived(pollOf(msg));
  let replyId = $derived(msg.content?.["m.relates_to"]?.["m.in_reply_to"]?.event_id ?? "");
  let dc = $derived(msg.content?.["com.omnichat.discord"] ?? null);
  /** The text as shown: its formatting, links, Discord's emoji, pills and times. */
  let shownText = $derived.by(() => {
    const esc = (x: string) => x.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
    if (msg.content?.["com.omnichat.snap"]?.kind === "encrypted") return esc(t("Encrypted for your phone. Open Snapchat on your phone, then reopen this chat to read it here."));
    // A group's system line, and the texts the engine writes (a notice, "Contact: Ana", a
    // message not shown here): in the app's language.
    const notice = msg.content?.["com.omnichat.notice"];
    if (notice && !msg.redacted) return esc(noticeSentence(notice, msg.mine, msg.sender_name || t("Someone")));
    const said = msgSaid(msg);
    if (said !== null) return richText({ ...msg, content: { msgtype: msg.content?.msgtype, body: said } } as Message, "", said);
    return richText(msg, network, body);
  });
  /** A spoiler shows on a click, and hides on the next. */
  function spoiler(e: MouseEvent) {
    const s = (e.target as HTMLElement).closest(".spoiler");
    if (s) s.classList.toggle("shown");
  }
  let forwarded = $derived(!!msg.content?.["com.omnichat.forwarded"]);
</script>

<div class="msg" class:mine={msg.mine} class:first class:last class:highlight class:fresh class:snapstyle id={"m-" + msg.id}>
  {#if !msg.mine && !snapstyle}
    <div class="av">
      {#if showAvatar}<Avatar name={msg.sender_name} src={avatar} size={28} />{/if}
    </div>
  {/if}
  <div class="col">
    {#if snapstyle && first}
      <!-- Snapchat: "ME" or the friend's name over each run of messages, in red or blue. -->
      <div class="snapname">{msg.mine ? t("ME") : (msg.sender_name || "").toUpperCase()}</div>
    {:else if showName && first && !msg.mine}
      <div class="sender">{msg.sender_name}</div>
    {/if}
    {#if replyId}
      <button class="reply-ref" onclick={() => onjump(replyId)}>
        <span class="bar"></span>
        <span class="ref-text ellipsis">
          {#if replied}<b>{replied.mine ? t("You") : replied.sender_name}</b> {previewOf(replied)}{:else}…{/if}
        </span>
      </button>
    {/if}
    <div class="line">
      <!-- svelte-ignore a11y_no_static_element_interactions -->
      <div
        class="bubble"
        class:bare
        class:media={isMedia}
        class:emoji={type === "m.text" && bigEmoji(body)}
        class:deleted={msg.redacted || msg.deleted}
        oncontextmenu={(e) => onmenu(msg, e)}
      >
        {#if forwarded}<div class="fwd">↪ {t("Forwarded")}</div>{/if}
        {#if msg.redacted}
          <span class="gone">{t("Message deleted")}</span>
        {:else if poll}
          <Poll {msg} {roomId} />
        {:else if isWaCard(msg)}
          <WhatsAppCards {msg} {roomId} />
        {:else if isMedia}
          <MediaView {msg} {roomId} {onopen} />
          {#if caption}<div class="text caption">{#each linkify(caption) as part}{#if part.href}<a href={part.href} target="_blank" rel="noreferrer">{part.text}</a>{:else}{part.text}{/if}{/each}</div>{/if}
        {:else if type === "m.text" || type === "m.notice" || type === "m.emote" || !type}
          {#if tiktokShare(msg)}
            <LinkPreview {msg} />
            {@const rest = body.split("\n").filter((l) => l.trim() && !/tiktok\.com\/@[^/]*\/video\//.test(l)).join("\n")}
            {#if rest}<div class="text">{rest}</div>{/if}
          {:else if !(dc?.summary && (dc.embeds?.length || dc.components?.length))}
            <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
            <div class="text rich" class:notice={type === "m.notice"} onclick={spoiler}>
              {#if type === "m.emote"}<i>* {msg.sender_name} </i>{/if}{@html shownText}
            </div>
          {/if}
        {:else}
          <div class="text gone">{body || t("Not supported yet")}</div>
        {/if}
        {#if dc}<DiscordExtras {msg} {roomId} />{/if}
        {#if !tiktokShare(msg) && previewsOf(msg).length && !dc?.embeds?.length}<LinkPreview {msg} />{/if}
        {#if network === "whatsapp" && !msg.mine && inviteLinkOf(msg)}<WhatsAppCards {msg} {roomId} linkOnly />{/if}
        {#if msg.deleted}<div class="meta-note">{t("Deleted by its sender")}</div>{/if}
      </div>
      <div class="actions">
        <span class="when" title={fullDate(msg.ts)}>{clock(msg.ts)}</span>
        {#if onreact}<button class="act" aria-label={t("React")} title={t("React")} onclick={(e) => onreact(msg, e)}><Smiley size={16} /></button>{/if}
        {#if onreply}<button class="act" aria-label={t("Reply")} title={t("Reply")} onclick={() => onreply(msg)}><ArrowBendUpLeft size={16} /></button>{/if}
        <button class="act" aria-label={t("More")} onclick={(e) => onmenu(msg, e)}><DotsThree size={16} weight="bold" /></button>
      </div>
    </div>
    {#if msg.reactions.length}
      <div class="reactions">
        {#each msg.reactions as r (r.key)}
          <button class="react" class:own={r.mine} onclick={() => onreactionclick(msg, r.key)}>
            <span>{r.key}</span>{#if r.count > 1}<span class="rc">{r.count}</span>{/if}
          </button>
        {/each}
      </div>
    {/if}
    {#if keepMeta || msg.status === "failed" || msg.status === "pending" || (msg.starred && last)}
      <div class="meta">
        {#if msg.starred}<Star size={10} weight="fill" />{/if}
        {#if msg.edited}<span>{t("Edited")} ·</span>{/if}
        <span>{clock(msg.ts)}</span>
        {#if msg.mine}
          {#if msg.status === "failed"}
            <span class="failed" title={msg.status_msg}><WarningCircle size={12} weight="fill" /> {t("Failed to send")}</span>
          {:else if msg.status === "pending"}
            <Clock size={11} />
          {:else if network === "discord"}
            <span title={t("Sent")}><Check size={12} /></span>
          {:else if msg.read || msg.status === "read" || msg.status === "played"}
            <span class="read"><Checks size={13} weight="bold" /></span>
          {:else if msg.status === "delivered"}
            <Checks size={13} />
          {:else}
            <Check size={12} />
          {/if}
        {/if}
      </div>
    {/if}
  </div>
</div>

<style>
  .msg {
    display: flex;
    gap: 8px;
    padding: 1.5px clamp(12px, 3cqi, 34px);
    align-items: flex-end;
  }
  .msg.first {
    margin-top: 12px;
  }
  .msg.mine {
    flex-direction: row-reverse;
  }
  .msg.fresh {
    animation: msg-in 0.32s cubic-bezier(0.2, 0.9, 0.25, 1.15);
    transform-origin: 16px 100%;
  }
  .msg.fresh.mine {
    transform-origin: calc(100% - 16px) 100%;
  }
  @keyframes msg-in {
    from {
      opacity: 0;
      transform: translateY(10px) scale(0.94);
    }
  }
  .msg.highlight .bubble {
    animation: flash 1.6s ease-out;
  }
  @keyframes flash {
    0%,
    40% {
      box-shadow: 0 0 0 4px color-mix(in srgb, var(--yellow) 70%, transparent);
    }
    100% {
      box-shadow: none;
    }
  }
  .av {
    width: 28px;
    flex: none;
    align-self: flex-end;
    margin-bottom: 2px;
  }
  .col {
    display: flex;
    flex-direction: column;
    max-width: min(72%, 560px);
    min-width: 0;
    align-items: flex-start;
  }
  .mine .col {
    align-items: flex-end;
  }
  /* Snapchat: no bubbles, a red (ours) or blue (theirs) line, everything on the left. */
  .msg.snapstyle,
  .msg.snapstyle .line {
    flex-direction: row;
  }
  .msg.snapstyle .col {
    align-items: flex-start;
    max-width: min(80%, 640px);
  }
  .msg.snapstyle .bubble:not(.bare) {
    background: none;
    color: var(--text);
    border-radius: 0;
    border-left: 2px solid var(--snap-theirs, #0eadff);
    padding-left: 2px;
  }
  .msg.snapstyle.mine .bubble:not(.bare) {
    border-left-color: var(--snap-mine, #f23c57);
  }
  .msg.snapstyle .bubble:not(.bare) .text {
    padding: 2px 10px;
  }
  .msg.snapstyle.first {
    margin-top: 10px;
  }
  .snapname {
    font-size: 11px;
    font-weight: 700;
    letter-spacing: 0.04em;
    margin: 0 0 3px;
    color: var(--snap-theirs, #0eadff);
  }
  .mine .snapname {
    color: var(--snap-mine, #f23c57);
  }
  .sender {
    font-size: 11.5px;
    color: var(--text-2);
    margin: 0 0 2px 12px;
  }
  .line {
    display: flex;
    align-items: center;
    gap: 6px;
    max-width: 100%;
  }
  .mine .line {
    flex-direction: row-reverse;
  }
  .bubble {
    position: relative;
    background: var(--bubble-in);
    color: var(--bubble-in-text);
    border-radius: var(--r-bubble);
    min-width: 0;
    max-width: 100%;
    overflow: hidden;
    --play-icon: var(--bubble-in);
  }
  .mine .bubble {
    background: var(--bubble-out);
    color: var(--bubble-out-text);
    --play-icon: var(--bubble-out);
  }
  .msg:not(.snapstyle) .bubble:not(.bare) {
    box-shadow: inset 0 1px 0 rgb(255 255 255 / 12%), 0 1px 2px rgb(0 0 0 / 5%);
  }
  .msg.mine:not(.snapstyle) .bubble:not(.bare) {
    background: linear-gradient(165deg, transparent, rgb(0 0 0 / 10%)), var(--bubble-out);
  }
  .msg:not(.snapstyle):not(.first):not(.mine) .bubble:not(.bare) {
    border-top-left-radius: 7px;
  }
  .msg.mine:not(.snapstyle):not(.first) .bubble:not(.bare) {
    border-top-right-radius: 7px;
  }
  .msg.last:not(.mine) .bubble:not(.bare) {
    border-bottom-left-radius: var(--r-tail, 5px);
  }
  .msg.last.mine .bubble:not(.bare) {
    border-bottom-right-radius: var(--r-tail, 5px);
  }
  .bubble.bare {
    background: none !important;
    color: var(--text);
  }
  .bubble.emoji .text {
    font-size: 40px;
    line-height: 1.15;
    padding: 0 2px;
  }
  .text {
    padding: 9px 14px;
    font-size: 15px;
    line-height: 1.38;
    letter-spacing: -0.012em;
    white-space: pre-wrap;
    word-break: break-word;
    overflow-wrap: anywhere;
    user-select: text;
  }
  /* Formatting (util/rich.ts). */
  .rich :global(a) {
    color: inherit;
    text-decoration: underline;
  }
  .msg:not(.mine) .rich :global(a) {
    color: var(--blue);
  }
  .rich :global(code) {
    font-family: ui-monospace, "JetBrains Mono", "Cascadia Mono", monospace;
    font-size: 0.9em;
    padding: 1px 4px;
    border-radius: 4px;
    background: color-mix(in srgb, currentColor 14%, transparent);
  }
  .rich :global(pre) {
    margin: 4px 0;
    padding: 8px 10px;
    border-radius: 8px;
    background: color-mix(in srgb, currentColor 10%, transparent);
    white-space: pre-wrap;
    overflow-x: auto;
  }
  .rich :global(pre code) {
    background: none;
    padding: 0;
  }
  .rich :global(blockquote) {
    margin: 2px 0;
    padding-left: 9px;
    border-left: 3px solid color-mix(in srgb, currentColor 45%, transparent);
  }
  .rich :global(ul),
  .rich :global(ol) {
    margin: 2px 0;
    padding-left: 20px;
    white-space: normal;
  }
  .rich :global(h1),
  .rich :global(h2),
  .rich :global(h3) {
    margin: 4px 0 2px;
    font-size: 1.12em;
  }
  .rich :global(p) {
    margin: 0;
  }
  .rich :global(.spoiler) {
    background: currentColor;
    border-radius: 4px;
    cursor: pointer;
    transition: background 0.15s;
  }
  .rich :global(.spoiler.shown) {
    background: color-mix(in srgb, currentColor 14%, transparent);
  }
  .rich :global(.emo) {
    width: 1.4em;
    height: 1.4em;
    vertical-align: -0.35em;
    object-fit: contain;
  }
  .rich :global(.pill) {
    --pill: #5865f2;
    padding: 0 3px;
    border-radius: 4px;
    font-weight: 500;
    color: color-mix(in srgb, var(--pill) 55%, var(--text));
    background: color-mix(in srgb, var(--pill) 28%, transparent);
  }
  .rich :global(.pill.role) {
    color: var(--pill);
    background: color-mix(in srgb, var(--pill) 14%, transparent);
  }
  .text.caption {
    padding-top: 6px;
  }
  .text.notice {
    opacity: 0.85;
  }
  .text a {
    color: inherit;
    text-decoration: underline;
  }
  .bubble:not(.mine) .text a {
    color: var(--blue);
  }
  .mine .text a {
    color: inherit;
  }
  .gone {
    display: block;
    padding: 7px 12px;
    font-style: italic;
    opacity: 0.6;
  }
  .bubble.deleted {
    opacity: 0.75;
  }
  .meta-note {
    font-size: 10.5px;
    opacity: 0.7;
    padding: 0 12px 6px;
    font-style: italic;
  }
  .fwd {
    font-size: 11px;
    opacity: 0.7;
    padding: 6px 12px 0;
  }
  .reply-ref {
    display: flex;
    align-items: center;
    gap: 6px;
    max-width: min(320px, 100%);
    padding: 7px 11px;
    margin: 2px 0 4px;
    font-size: 12px;
    color: var(--text-2);
    border-radius: 10px;
    background: var(--fill);
    text-align: left;
  }
  .bar {
    width: 2.5px;
    align-self: stretch;
    border-radius: 2px;
    background: var(--blue);
    flex: none;
  }
  .ref-text {
    min-width: 0;
    color: color-mix(in srgb, var(--text) 75%, transparent);
  }
  .actions {
    display: flex;
    gap: 2px;
    opacity: 0;
    transform: translateX(-4px);
    transition: opacity 0.16s, transform 0.2s var(--ease-out);
    flex: none;
  }
  .mine .actions {
    transform: translateX(4px);
  }
  /* Reserve horizontal space for text when the chat shares a narrow window. */
  @container (max-width: 570px) {
    .col {
      max-width: 83%;
    }
    .line {
      position: relative;
    }
    .actions {
      position: absolute;
      inset-inline-start: 0;
      bottom: 100%;
      z-index: 3;
      border-radius: 999px;
      padding: 3px 5px;
      align-items: center;
      background: var(--card);
      box-shadow: var(--shadow-soft);
      border: 1px solid var(--glass-border);
      pointer-events: none;
    }
    .mine .actions {
      inset-inline-start: auto;
      inset-inline-end: 0;
    }
  }
  .msg:hover .actions, .actions:focus-within {
    pointer-events: auto;
    opacity: 1;
    transform: none;
  }
  .act {
    width: 26px;
    height: 26px;
    border-radius: 50%;
    display: flex;
    align-items: center;
    justify-content: center;
    color: var(--text-2);
  }
  .act:hover {
    background: var(--hover);
    color: var(--text);
  }
  .reactions {
    display: flex;
    flex-wrap: wrap;
    gap: 3px;
    margin: -4px 8px 0;
    position: relative;
    z-index: 1;
  }
  .react {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    padding: 1px 7px;
    border-radius: 999px;
    background: var(--card);
    box-shadow: 0 0 0 1.5px var(--window), var(--shadow-soft);
    font-size: 13px;
  }
  .react.own {
    background: color-mix(in srgb, var(--blue) 22%, var(--card));
  }
  .rc {
    font-size: 11px;
    color: var(--text-2);
  }
  .meta {
    display: flex;
    align-items: center;
    gap: 4px;
    font-size: 10.5px;
    color: var(--text-2);
    margin: 3px 6px 0;
  }
  /* The time shows on hover beside the bubble, in room kept for it: nothing moves. */
  .when {
    font-size: 10.5px;
    color: var(--text-3);
    padding: 0 4px;
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }
  .read {
    color: var(--blue);
    display: inline-flex;
  }
  .failed {
    color: var(--red);
    display: inline-flex;
    align-items: center;
    gap: 3px;
  }
</style>
