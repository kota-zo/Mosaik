<script lang="ts">
  // A Discord message's embeds and its bot's buttons, menus and layout, under its text
  // (DiscordExtras.kt on Android).
  import { api, type Message } from "../../engine/models";
  import { mediaSrc } from "../../engine/networks";
  import { parse } from "../../engine/transport";
  import { openWeb } from "../../util/links";
  import { t } from "../../i18n";
  import { app } from "../../state/app.svelte";
  import { richText } from "../../util/rich";
  import { openMenu, type MenuItem } from "../../ui/menu.svelte";

  let { msg, roomId }: { msg: Message; roomId: string } = $props();

  let d = $derived(msg.content?.["com.omnichat.discord"] ?? {});
  let embeds = $derived<any[]>(d.embeds ?? []);
  let blocks = $derived<any[]>(d.components ?? []);
  let busy = $state<string | null>(null);
  let picking = $state<{ c: any; options: any[]; chosen: string[] } | null>(null);

  const BUTTON: Record<number, string> = { 1: "#5865f2", 2: "#4e5058", 3: "#248046", 4: "#da373c", 5: "#4e5058", 6: "#4e5058" };

  /** A bit of Discord text, formatted, as the message's own text is. */
  const rich = (text: string, html: string) => richText({ ...msg, content: { ...msg.content, body: text, format: html ? "org.matrix.custom.html" : "", formatted_body: html } } as Message, "discord", text);

  async function press(type: number, customId: string, values: string[] | null) {
    if (busy) return;
    busy = customId;
    await app.run(() => api.discordPress(roomId, msg.id, type, customId, values ? JSON.stringify(values) : ""));
    // Discord's app waits for the bot's answer; a short pause shows it was sent.
    setTimeout(() => (busy = null), 800);
  }

  function button(c: any) {
    if (c.style === 5 && c.url) openWeb(c.url);
    else if (c.custom_id) press(2, c.custom_id, null);
  }

  /** A bot's menu: one pick at once, or several with OK. Menus of people, roles and channels
   *  (types 5 to 8) are filled by the engine when opened. */
  async function select(e: MouseEvent, c: any) {
    const kind = c.type;
    let options: any[] = kind === 3 ? (c.options ?? []) : [];
    if (kind !== 3) options = parse<any[]>(await api.discordSelectChoices(roomId, kind, JSON.stringify(c.channel_types ?? [])).catch(() => "[]"), []);
    if (!options.length) {
      app.run(() => Promise.reject(t("Nothing to pick here yet")));
      return;
    }
    const max = Math.max(1, c.max_values ?? 1);
    if (max === 1) {
      openMenu(e, options.map((o): MenuItem => ({ label: o.label + (o.description ? ` — ${o.description}` : ""), action: () => press(kind, c.custom_id, [o.value]) })));
    } else picking = { c, options, chosen: [] };
  }

  const usable = (c: any) => c.type >= 3 && c.type <= 8 && c.type !== 4 && !c.disabled && (c.type !== 3 || (c.options ?? []).length > 0);
</script>

{#if embeds.length || blocks.length}
  <div class="extras">
    {#each embeds as e, i (i)}
      <div class="embed" style:--bar={e.color || "var(--fill-strong)"}>
        <div class="ebody">
          <div class="etext">
            {#if e.provider}<div class="prov">{e.provider}</div>{/if}
            {#if e.author}
              <div class="author">
                {#if e.author.icon?.startsWith("https://")}<img src={mediaSrc(e.author.icon)} alt="" />{/if}
                {#if e.author.url?.startsWith("https://")}<a href={e.author.url} target="_blank" rel="noreferrer">{e.author.name}</a>{:else}<span>{e.author.name}</span>{/if}
              </div>
            {/if}
            {#if e.title}
              {#if /^https?:\/\//.test(e.url ?? "")}<a class="etitle link" href={e.url} target="_blank" rel="noreferrer">{e.title}</a>{:else}<div class="etitle">{e.title}</div>{/if}
            {/if}
            {#if e.description}<div class="rich">{@html rich(e.description, e.description_html ?? "")}</div>{/if}
          </div>
          {#if e.thumbnail?.url}<img class="thumb" src={mediaSrc(e.thumbnail.url)} alt="" loading="lazy" />{/if}
        </div>
        {#if e.fields?.length}
          <div class="fields">
            {#each e.fields as f}
              <div class="field-e" class:inline={f.inline}>
                <b>{f.name}</b>
                <div class="rich">{@html rich(f.value ?? "", f.value_html ?? "")}</div>
              </div>
            {/each}
          </div>
        {/if}
        {#if e.image?.url}<img class="eimg" src={mediaSrc(e.image.url)} alt="" loading="lazy" />{/if}
        {#if e.video?.startsWith?.("https://")}<a class="link" href={e.video} target="_blank" rel="noreferrer">▶ {t("Play the video")}</a>{/if}
        {#if e.footer}
          <div class="footer">
            {#if e.footer.icon?.startsWith("https://")}<img src={mediaSrc(e.footer.icon)} alt="" />{/if}
            <span>{e.footer.text}</span>
          </div>
        {/if}
      </div>
    {/each}

    {#each blocks as b, i (i)}
      <div class="block" class:accent={!!b.accent} style:--bar={b.accent || "transparent"}>
        {#if b.row}
          <div class="row-c">
            {#each b.row as c}
              {#if c.type === 2}
                <button
                  class="dbtn"
                  style:background={BUTTON[c.style ?? 2] ?? BUTTON[2]}
                  disabled={c.disabled || c.style === 6 || busy === c.custom_id}
                  onclick={() => button(c)}
                >
                  {#if c.emoji}
                    {#if c.emoji.id}<img class="bemo" src={mediaSrc(`https://cdn.discordapp.com/emojis/${c.emoji.id}.webp?size=48`)} alt={c.emoji.name} />{:else}<span>{c.emoji.name}</span>{/if}
                  {/if}
                  <span class="ellipsis">{c.label ?? ""}</span>
                  {#if c.style === 5}<span>↗</span>{/if}
                </button>
              {:else}
                <button class="dsel" disabled={!usable(c) || busy === c.custom_id} onclick={(e) => select(e, c)}>
                  <span class="ellipsis">{c.placeholder || t("Make a selection")}</span><span>▾</span>
                </button>
              {/if}
            {/each}
          </div>
        {:else if b.text}
          <div class="rich">{@html rich(b.text, b.text_html ?? "")}</div>
        {:else if b.media}
          <div class="media-row">
            {#each b.media.slice(0, 4) as m}{#if m?.url}<img src={mediaSrc(m.url)} alt="" loading="lazy" />{/if}{/each}
          </div>
        {:else if b.file}
          <div>📎 {b.file}</div>
        {:else if b.separator}
          <hr />
        {/if}
      </div>
    {/each}
  </div>
{/if}

{#if picking}
  {@const p = picking}
  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
  <div class="pick-scrim" onclick={() => (picking = null)}>
    <div class="pick glass" onclick={(e) => e.stopPropagation()}>
      <h4>{p.c.placeholder || t("Make a selection")}</h4>
      <div class="opts">
        {#each p.options as o}
          <label class="opt">
            <input
              type="checkbox"
              checked={p.chosen.includes(o.value)}
              onchange={() => {
                const has = p.chosen.includes(o.value);
                if (has) p.chosen = p.chosen.filter((v) => v !== o.value);
                else if (p.chosen.length < (p.c.max_values ?? 1)) p.chosen = [...p.chosen, o.value];
              }}
            />
            <span>{o.label}{#if o.description}<small>{o.description}</small>{/if}</span>
          </label>
        {/each}
      </div>
      <div class="pick-foot">
        <button class="btn" onclick={() => (picking = null)}>{t("Cancel")}</button>
        <button
          class="btn primary"
          disabled={p.chosen.length < (p.c.min_values ?? 1)}
          onclick={() => {
            press(p.c.type, p.c.custom_id, p.chosen);
            picking = null;
          }}>OK</button
        >
      </div>
    </div>
  </div>
{/if}

<style>
  .extras {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 0 8px 8px;
    max-width: 440px;
  }
  .embed {
    border-left: 4px solid var(--bar);
    border-radius: 6px;
    background: color-mix(in srgb, var(--text) 6%, transparent);
    padding: 8px 12px 10px 10px;
    display: flex;
    flex-direction: column;
    gap: 6px;
    font-size: 13px;
    user-select: text;
  }
  .ebody {
    display: flex;
    gap: 10px;
  }
  .etext {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .prov {
    font-size: 11px;
    opacity: 0.7;
  }
  .author {
    display: flex;
    align-items: center;
    gap: 6px;
    font-weight: 600;
    font-size: 12.5px;
  }
  .author img,
  .footer img {
    width: 18px;
    height: 18px;
    border-radius: 50%;
  }
  .etitle {
    font-weight: 700;
  }
  .link {
    color: #00a8fc;
  }
  .thumb {
    width: 76px;
    height: 76px;
    object-fit: cover;
    border-radius: 4px;
    flex: none;
  }
  .fields {
    display: flex;
    flex-wrap: wrap;
    gap: 6px 14px;
  }
  .field-e {
    width: 100%;
  }
  .field-e.inline {
    width: auto;
    min-width: 90px;
    max-width: 190px;
  }
  .eimg {
    max-width: 100%;
    max-height: 300px;
    border-radius: 4px;
    object-fit: contain;
    align-self: flex-start;
  }
  .footer {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 11px;
    opacity: 0.75;
  }
  .block.accent {
    border-left: 3px solid var(--bar);
    padding-left: 8px;
  }
  .row-c {
    display: flex;
    flex-wrap: wrap;
    gap: 6px 8px;
  }
  .dbtn {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    min-height: 32px;
    max-width: 240px;
    padding: 5px 14px;
    border-radius: 8px;
    color: #fff;
    font-weight: 500;
    font-size: 13px;
  }
  .dbtn:hover:not(:disabled) {
    filter: brightness(1.12);
  }
  .dbtn:disabled,
  .dsel:disabled {
    opacity: 0.5;
  }
  .bemo {
    width: 18px;
    height: 18px;
  }
  .dsel {
    display: flex;
    justify-content: space-between;
    gap: 8px;
    min-width: 200px;
    max-width: 360px;
    padding: 9px 12px;
    border-radius: 6px;
    background: color-mix(in srgb, var(--text) 10%, transparent);
    color: var(--text-2);
    font-size: 13px;
  }
  .media-row {
    display: flex;
    gap: 4px;
  }
  .media-row img {
    max-height: 220px;
    max-width: 100%;
    border-radius: 4px;
    object-fit: contain;
  }
  hr {
    border: none;
    border-top: 1px solid var(--separator);
    margin: 2px 0;
  }
  .pick-scrim {
    border-radius: var(--r-frame, 0);
    overflow: hidden;
    position: fixed;
    inset: 0;
    z-index: 60;
    background: var(--scrim);
    display: flex;
    align-items: center;
    justify-content: center;
  }
  .pick {
    width: 340px;
    max-height: 70vh;
    border-radius: 18px;
    padding: 16px;
    display: flex;
    flex-direction: column;
    gap: 10px;
    background: var(--card);
  }
  .pick h4 {
    margin: 0;
  }
  .opts {
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .opt {
    display: flex;
    gap: 8px;
    align-items: flex-start;
  }
  .opt small {
    display: block;
    color: var(--text-2);
  }
  .pick-foot {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }
</style>
