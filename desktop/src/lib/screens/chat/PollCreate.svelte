<script lang="ts">
  // Makes a poll, offering only what the chat's network allows (`limits`, the chat's
  // caps.poll): several answers, a quiz and its right answer, public votes, an end, an emoji
  // per answer, the lengths. As on Android (PollCard.kt, PollDialog).
  import { untrack } from "svelte";
  import { api } from "../../engine/models";
  import { t } from "../../i18n";
  import { app } from "../../state/app.svelte";
  import Modal from "../../ui/Modal.svelte";
  import Switch from "../../ui/Switch.svelte";
  import { durationText, problem, textLength, type NewPoll, type PollLimits } from "../../util/polls";

  let { roomId, network, limits, onclose }: { roomId: string; network: string; limits: PollLimits; onclose: () => void } = $props();

  const durations = $derived(limits.durations ?? []);
  const maxOptions = $derived(limits.max_options ?? 12);
  const maxQuestion = $derived(limits.max_question ?? 255);
  const maxOption = $derived(limits.max_option ?? 100);
  const len = (s: string) => textLength(s, network);
  const cut = (s: string, max: number) => {
    while (len(s) > max) s = s.slice(0, -1);
    return s;
  };

  let question = $state("");
  let options = $state(["", ""]);
  let emojis = $state(["", ""]);
  // The form starts from the network's limits (the modal is made again for another chat).
  let multiple = $state(untrack(() => !!limits.multiple_only));
  let quiz = $state(false);
  let right = $state(-1);
  let isPublic = $state(false);
  let hours = $state(untrack(() => (durations.includes(24) ? 24 : (durations[0] ?? 0))));
  let sending = $state(false);

  function setOption(i: number, v: string) {
    options[i] = cut(v, maxOption);
    // A new empty line once the last one is filled, up to the network's count.
    if (i === options.length - 1 && v.trim() && options.length < maxOptions) {
      options.push("");
      emojis.push("");
    }
  }

  let filled = $derived(options.map((o, i) => [o.trim(), i] as const).filter(([o]) => o));
  let spec = $derived<NewPoll>({
    question: question.trim(),
    answers: filled.map(([o]) => o),
    multiple: multiple && !quiz,
    quiz: quiz ? filled.findIndex(([, i]) => i === right) : -1,
    public: isPublic,
    hours,
    emojis: limits.emoji ? filled.map(([, i]) => (emojis[i] ?? "").trim()) : [],
  });
  let issue = $derived(problem(spec, limits, network));

  async function send() {
    if (issue || (quiz && spec.quiz < 0) || sending) return;
    sending = true;
    const ok = await app.run(() => api.createPoll(roomId, JSON.stringify(spec)).then(() => true));
    sending = false;
    if (ok) onclose();
  }

  function durationLabel(h: number) {
    const [k, n] = durationText(h);
    return n === undefined ? t(k) : t(k, n);
  }
</script>

<Modal {onclose} title={t("New poll")} width={440}>
  <div class="form">
    <label class="lab">
      <span class="top">{t("Question")}<span class="count">{len(question)}/{maxQuestion}</span></span>
      <input class="field" value={question} oninput={(e) => (question = cut(e.currentTarget.value, maxQuestion))} />
    </label>
    {#each options as o, i (i)}
      <div class="opt">
        {#if quiz}<input type="radio" name="right" checked={right === i} disabled={!o.trim()} onchange={() => (right = i)} aria-label={t("Pick the right answer.")} />{/if}
        {#if limits.emoji}<input class="field emo" placeholder="🙂" value={emojis[i] ?? ""} oninput={(e) => (emojis[i] = e.currentTarget.value.slice(0, 32))} />{/if}
        <input class="field grow" placeholder={t("Option %1", i + 1)} value={o} oninput={(e) => setOption(i, e.currentTarget.value)} />
      </div>
    {/each}
    {#if limits.multiple && !limits.multiple_only && !quiz}
      <div class="row"><span class="grow">{t("Allow multiple answers")}</span><Switch checked={multiple} onchange={(v) => (multiple = v)} /></div>
    {/if}
    {#if limits.multiple_only}<p class="note">{t("Several answers can be chosen.")}</p>{/if}
    {#if limits.quiz}
      <div class="row">
        <span class="grow">{t("Quiz (one right answer)")}</span>
        <Switch
          checked={quiz}
          onchange={(v) => {
            quiz = v;
            if (v) multiple = false;
          }}
        />
      </div>
      {#if quiz}<p class="note">{t("Pick the right answer with the button next to it.")}</p>{/if}
    {/if}
    {#if limits.public_choice}
      <div class="row"><span class="grow">{t("Show who voted")}</span><Switch checked={isPublic} onchange={(v) => (isPublic = v)} /></div>
    {/if}
    {#if durations.length}
      <div class="lab">{t("Lasts")}</div>
      <div class="chips">
        {#each durations as h (h)}
          <button class="chip" class:on={hours === h} onclick={() => (hours = h)}>{durationLabel(h)}</button>
        {/each}
      </div>
    {/if}
    {#if issue && (question.trim() || filled.length)}<p class="err">{t(issue)}</p>{/if}
  </div>
  {#snippet footer()}
    <button class="btn" onclick={onclose}>{t("Cancel")}</button>
    <button class="btn primary" disabled={!!issue || (quiz && spec.quiz < 0) || sending} onclick={send}>{t("Send")}</button>
  {/snippet}
</Modal>

<style>
  .form {
    display: flex;
    flex-direction: column;
    gap: 8px;
    max-height: 62vh;
    overflow-y: auto;
  }
  .field {
    font-size: 13.5px;
    padding: 8px 11px;
  }
  .lab {
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: 12px;
    color: var(--text-2);
  }
  .top {
    display: flex;
    justify-content: space-between;
  }
  .count {
    font-variant-numeric: tabular-nums;
  }
  .opt,
  .row {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .row {
    font-size: 13px;
    padding: 2px 0;
  }
  .grow {
    flex: 1;
    min-width: 0;
  }
  .emo {
    width: 54px;
    text-align: center;
  }
  .note {
    font-size: 12px;
    color: var(--text-2);
    margin: 0;
  }
  .err {
    font-size: 12px;
    color: var(--red);
    margin: 0;
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .chip {
    padding: 4px 10px;
    border-radius: 999px;
    font-size: 12.5px;
    background: var(--fill);
    color: inherit;
  }
  .chip.on {
    background: var(--blue);
    color: #fff;
  }
</style>
