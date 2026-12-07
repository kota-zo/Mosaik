<script lang="ts">
  // A poll in a chat, as on Android (ui/PollCard.kt): the question, each answer with its votes
  // and who voted when that is known, the user's choice. A click votes (shown at once, put back
  // if the network refuses), a click on the chosen answer takes the vote back where the network
  // allows, a right-click or "See votes" lists who voted. Whoever made it can close it where
  // the network allows; a poll with an end shows it.
  import { untrack } from "svelte";
  import { api, type Message } from "../../engine/models";
  import { mediaSrc } from "../../engine/networks";
  import { onChange, parse } from "../../engine/transport";
  import { clock, fullDate, t } from "../../i18n";
  import { app } from "../../state/app.svelte";
  import Modal from "../../ui/Modal.svelte";
  import { firstLook, parsePoll, tap, withMine, type PollAnswer, type PollState, type PollVoter } from "../../util/polls";

  let { msg, roomId }: { msg: Message; roomId: string } = $props();

  let poll = $state<PollState | null>(null);
  // Votes on their way: the network's copies wait until they are answered.
  let sending = 0;
  let votersOf = $state<string | null>(null);
  let fetched = $state<Record<string, PollVoter[]>>({});
  let closing = $state(false);

  async function load() {
    const v = parsePoll(parse<any>(await api.pollState(msg.id).catch(() => ""), null));
    if (v && sending === 0) poll = v;
  }

  $effect(() => {
    const [id, room] = [msg.id, roomId];
    untrack(() => {
      poll = firstLook(msg.content, msg.mine);
      load();
    });
    api.refreshPoll(room, id).catch(() => {});
    // A vote (anyone's), new results, the poll closed: drawn again.
    return onChange((c) => {
      if (c.room_id === room && (c.kind === "event" || (c.kind === "event_update" && c.event_id === id))) load();
    });
  });

  async function vote(answer: string) {
    if (!poll) return;
    const next = tap(poll, answer);
    if (!next) return;
    const before = poll;
    poll = withMine(poll, next);
    sending++;
    const ok = await app.run(() => api.votePoll(roomId, msg.id, JSON.stringify(next)).then(() => true));
    sending--;
    if (!ok) poll = before;
    load();
  }

  function click(a: PollAnswer) {
    if (!poll) return;
    if (tap(poll, a.id)) vote(a.id);
    else if (poll.can.voters) showVoters(a.id);
  }

  async function showVoters(only: string) {
    if (!poll) return;
    votersOf = only;
    fetched = {};
    for (const a of poll.answers) {
      if ((only && a.id !== only) || a.count === 0) continue;
      const list = parse<PollVoter[] | null>(await api.pollVoters(roomId, msg.id, a.id).catch(() => ""), null);
      if (list && votersOf === only) fetched = { ...fetched, [a.id]: list };
    }
  }

  async function closePoll() {
    closing = false;
    await app.run(() => api.closePoll(roomId, msg.id));
    load();
  }

  const name = (v: PollVoter) => (v.me ? t("You") : v.name || t("Unknown"));
  function names(list: PollVoter[], max: number): string {
    const all = list.map(name);
    return all.length <= max ? all.join(", ") : all.slice(0, max).join(", ") + " " + t("+%1", all.length - max);
  }
  const votes = (n: number) => (n === 1 ? t("1 vote") : t("%1 votes", n));
  const endLabel = (ms: number) => (ms - Date.now() < 86_400_000 ? clock(ms) : fullDate(ms));

  let hint = $derived(
    !poll ? "" : poll.closed ? t("Poll closed") : poll.quiz ? t("Quiz") : poll.multiple ? t("Select one or more") : t("Select one"),
  );
  let most = $derived(Math.max(1, ...(poll?.answers.map((a) => a.count) ?? [0])));
  let sum = $derived(Math.max(1, poll?.answers.reduce((n, a) => n + a.count, 0) ?? 0));
</script>

{#if poll}
  <div class="poll">
    <div class="q">{poll.question}</div>
    <div class="hint">{hint}{#if poll.expires && !poll.closed} · {t("Ends %1", endLabel(poll.expires))}{/if}</div>
    {#each poll.answers as a (a.id)}
      {@const can = !!tap(poll, a.id)}
      <button
        class="opt"
        class:mine={a.mine}
        class:right={a.correct === true}
        class:wrong={a.correct === false && a.mine}
        disabled={!can && !poll.can.voters}
        onclick={() => click(a)}
        oncontextmenu={(e) => {
          if (!poll?.can.voters) return;
          e.preventDefault();
          e.stopPropagation();
          showVoters(a.id);
        }}
      >
        <span class="row">
          <span class="mark" class:multi={poll.multiple} aria-hidden="true">{#if a.mine}{a.correct === false ? "✕" : "✓"}{/if}</span>
          {#if a.emoji?.url}<img class="emo" src={mediaSrc(a.emoji.url)} alt={a.emoji.name ?? ""} />{:else if a.emoji?.name}<span>{a.emoji.name}</span>{/if}
          <span class="label">{a.text}</span>
          <span class="n">{a.count}</span>
        </span>
        <span class="bar"><span class="fill" style="width:{Math.round((a.count / (poll.multiple ? most : sum)) * 100)}%"></span></span>
        {#if poll.voters_known && a.voters.length}<span class="who">{names(a.voters, 3)}</span>{/if}
      </button>
    {/each}
    <div class="foot">
      <span class="total">{votes(poll.total)}</span>
      {#if poll.can.voters && poll.total > 0}<button class="link" onclick={() => showVoters("")}>{t("See votes")}</button>{/if}
      {#if poll.can.close}<button class="link" onclick={() => (closing = true)}>{t("Close poll")}</button>{/if}
    </div>
  </div>

  {#if votersOf !== null}
    <Modal onclose={() => (votersOf = null)} title={poll.question} width={380}>
      <div class="voters">
        {#each poll.answers.filter((a) => !votersOf || a.id === votersOf) as a (a.id)}
          {@const list = fetched[a.id] ?? a.voters}
          <div class="va">
            <div class="vh">{a.emoji?.name && !a.emoji?.url ? a.emoji.name + " " : ""}{a.text} · {votes(a.count)}</div>
            {#if a.count === 0}
              <div class="dim">{t("No votes")}</div>
            {:else if list.length === 0}
              <div class="dim">{t("Who voted isn't shown for this poll.")}</div>
            {:else}
              {#each list as v (v.id)}<div>{name(v)}</div>{/each}
            {/if}
          </div>
        {/each}
      </div>
      {#snippet footer()}
        <button class="btn" onclick={() => (votersOf = null)}>{t("Close")}</button>
      {/snippet}
    </Modal>
  {/if}

  {#if closing}
    <Modal onclose={() => (closing = false)} title={t("Close this poll?")} width={360}>
      <p>{t("No one will be able to vote any more.")}</p>
      {#snippet footer()}
        <button class="btn" onclick={() => (closing = false)}>{t("Cancel")}</button>
        <button class="btn primary" onclick={closePoll}>{t("Close poll")}</button>
      {/snippet}
    </Modal>
  {/if}
{/if}

<style>
  .poll {
    padding: 10px 12px;
    min-width: 240px;
    max-width: 340px;
  }
  .q {
    font-weight: 600;
  }
  .hint {
    font-size: 11.5px;
    opacity: 0.7;
    margin: 2px 0 4px;
  }
  .opt {
    display: flex;
    flex-direction: column;
    gap: 3px;
    width: 100%;
    padding: 6px 6px;
    margin-top: 2px;
    border-radius: 8px;
    text-align: left;
    color: inherit;
    background: transparent;
  }
  .opt:not(:disabled):hover {
    background: color-mix(in srgb, currentColor 8%, transparent);
  }
  .opt:disabled {
    cursor: default;
  }
  .row {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .mark {
    flex: none;
    width: 16px;
    height: 16px;
    border-radius: 50%;
    box-shadow: inset 0 0 0 1.5px color-mix(in srgb, currentColor 55%, transparent);
    display: grid;
    place-items: center;
    font-size: 11px;
    line-height: 1;
  }
  .mark.multi {
    border-radius: 4px;
  }
  .mine .mark {
    box-shadow: inset 0 0 0 2px currentColor;
    font-weight: 700;
  }
  .right .mark {
    background: var(--green);
    box-shadow: none;
    color: #fff;
  }
  .wrong .mark {
    background: var(--red);
    box-shadow: none;
    color: #fff;
  }
  .emo {
    width: 18px;
    height: 18px;
  }
  .label {
    flex: 1;
    overflow-wrap: anywhere;
  }
  .n {
    opacity: 0.75;
    font-size: 12px;
    font-variant-numeric: tabular-nums;
  }
  .bar {
    display: block;
    height: 4px;
    border-radius: 2px;
    background: color-mix(in srgb, currentColor 14%, transparent);
    overflow: hidden;
  }
  .fill {
    display: block;
    height: 100%;
    background: color-mix(in srgb, currentColor 70%, transparent);
    transition: width 0.3s;
  }
  .right .fill {
    background: var(--green);
  }
  .who {
    font-size: 11px;
    opacity: 0.7;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .foot {
    display: flex;
    align-items: center;
    gap: 10px;
    margin-top: 6px;
    font-size: 11.5px;
  }
  .total {
    flex: 1;
    opacity: 0.7;
  }
  .link {
    background: none;
    color: inherit;
    font-weight: 600;
    padding: 2px 0;
    font-size: 12px;
  }
  .link:hover {
    text-decoration: underline;
  }
  .voters {
    display: flex;
    flex-direction: column;
    gap: 12px;
    max-height: 60vh;
    overflow-y: auto;
  }
  .vh {
    font-weight: 600;
    margin-bottom: 2px;
  }
  .dim {
    opacity: 0.65;
    font-size: 13px;
  }
</style>
