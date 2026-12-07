<script lang="ts">
  // "Invite friends" (Android's InviteScreen), in the Settings' look: the deal in one sentence,
  // the link and the invitation to copy, three steps, each friend's progress, the leaderboard,
  // the code to enter behind a row and the fine print at the bottom.
  import { onMount } from "svelte";
  import { openUrl } from "@tauri-apps/plugin-opener";
  import { inTauri } from "../engine/transport";
  import { longDate, t } from "../i18n";
  import { app } from "../state/app.svelte";
  import { referral, type Board } from "../state/referral.svelte";
  import { toast } from "../state/toast.svelte";
  import Spinner from "../ui/Spinner.svelte";
  import Segmented from "../ui/Segmented.svelte";
  import Switch from "../ui/Switch.svelte";
  import Modal from "../ui/Modal.svelte";
  import CaretRight from "phosphor-svelte/lib/CaretRight";

  let loading = $state(!referral.known);
  let board = $state<Board | null>(null);
  let boardError = $state("");
  let boardTab = $state("month");
  let code = $state("");
  let codeMsg = $state<{ ok: boolean; text: string } | null>(null);
  let codeBusy = $state(false);
  let entering = $state(false);
  let naming = $state(false);
  let name = $state("");

  let s = $derived(referral.status);

  onMount(async () => {
    await referral.load();
    if (!referral.known) await referral.opened(app.connected.length, true);
    loading = false;
    loadBoard();
  });

  async function loadBoard() {
    boardError = "";
    try {
      board = await referral.board();
    } catch (e) {
      boardError = (e as Error).message || t("Couldn't load the leaderboard. Check your connection.");
    }
  }

  function open(url: string) {
    if (inTauri) openUrl(url).catch(() => {});
    else window.open(url, "_blank");
  }

  async function copyMessage() {
    await navigator.clipboard.writeText(referral.message());
    toast(t("Invitation copied: paste it in a chat"));
  }
  async function copyLink() {
    await navigator.clipboard.writeText(s.link);
    toast(t("Copied"));
  }

  async function useCode() {
    codeBusy = true;
    codeMsg = null;
    const r = await referral.enter(code);
    codeBusy = false;
    if ("ok" in r) {
      codeMsg = { ok: true, text: t("Code accepted.") };
      code = "";
      app.loadPremium();
    } else if ("page" in r) {
      codeMsg = { ok: false, text: t("Confirm on the invitation page") };
      open(r.page);
    } else codeMsg = { ok: false, text: r.error };
  }

  async function setShow(show: boolean, newName = board?.me?.name ?? "") {
    if (show && !referral.nameOk(newName)) {
      name = newName;
      naming = true;
      return;
    }
    try {
      board = await referral.setBoard(show, newName);
      naming = false;
    } catch (e) {
      toast((e as Error).message, "error");
    }
  }

  const friends = (n: number) => (n === 1 ? t("1 friend") : t("%1 friends", String(n)));
  const monthName = (m: string) => {
    const [y, mo] = m.split("-").map(Number);
    if (!y || !mo) return m;
    return new Date(Date.UTC(y, mo - 1, 15)).toLocaleDateString(undefined, { month: "long", year: "numeric" });
  };
  let list = $derived(board ? (boardTab === "month" ? board.topMonth : board.topAll) : []);
</script>

<div class="invite">
  {#if loading}
    <div class="center"><Spinner /> <span class="dim">{t("Getting your invitation link…")}</span></div>
  {:else if !referral.known}
    <div class="center dim">{t("Connect to the internet to get your invitation link.")}</div>
  {:else if !s.programme}
    <div class="center dim">{t("The referral programme has ended.")}</div>
  {:else}
    <p class="deal">{t("You get %1 days of Premium for each friend who uses Mosaik. Your friend gets %2 days too.", String(s.referrerDays), String(s.inviteeDays))}</p>
    <div class="group">
      <div class="row">
        <span class="grow ellipsis mono dim">{s.link}</span>
        <button class="btn small" onclick={copyLink}>{t("Copy link")}</button>
        <button class="btn primary" onclick={copyMessage}>{t("Copy my invitation")}</button>
      </div>
    </div>
    {#if s.until > Date.now()}
      <p class="note">{t("You have free Premium until %1.", longDate(s.until))}</p>
    {/if}

    <div class="section-title">{t("How it works")}</div>
    <div class="group">
      {#each [t("Share your link with a friend."), t("They install Mosaik from your link and connect a network."), t("They use Mosaik on %1 different days.", String(s.needDays))] as step, i (i)}
        <div class="row"><span class="num">{i + 1}</span><span class="grow">{step}</span></div>
      {/each}
    </div>
    <p class="note">{t("That's it: you get %1 days of Premium, they get %2 days. It's automatic.", String(s.referrerDays), String(s.inviteeDays))}</p>

    <div class="section-title">{t("Your friends")}</div>
    <div class="group">
      {#if s.friends.length === 0}
        <div class="row dim">{t("No friends invited yet.")}</div>
      {:else}
        {#each s.friends as f, i (i)}
          <div class="row">
            <span class="grow">{t("Friend %1", String(s.friends.length - i))}</span>
            {#if f.counted}
              <span class="ok">{t("Counted: +%1 days", String(s.referrerDays))}</span>
            {:else if f.days <= 0}
              <span class="dim small">{t("Waiting for a network to be connected.")}</span>
            {:else}
              <span class="meter"><i style="width:{Math.min(100, (f.days * 100) / s.needDays)}%"></i></span>
              <span class="dim small">{t("Day %1 of %2", String(Math.min(f.days, s.needDays)), String(s.needDays))}</span>
            {/if}
          </div>
        {/each}
      {/if}
    </div>
    {#if s.friends.length > 0}
      <p class="note">{t("%1 counted, %2 on the way. You earned %3 days of Premium.", String(s.ok), String(s.pending), String(s.earned))}</p>
    {/if}

    <div class="section-title">{t("Top inviters")}</div>
    <div class="group">
      {#if boardError}
        <div class="row dim"><span class="grow">{boardError}</span> <button class="btn small" onclick={loadBoard}>{t("Retry")}</button></div>
      {:else if !board}
        <div class="row dim"><Spinner size={14} /> {t("Loading…")}</div>
      {:else}
        <div class="row">
          <span class="grow dim small">
            {#if board.winners > 0}
              {board.bonusDays === 30 || board.bonusDays === 0
                ? t("Top %1 of the month win 1 month of Premium!", String(board.winners))
                : t("Top %1 of the month win %2 days of Premium!", String(board.winners), String(board.bonusDays))}
            {/if}
          </span>
          <Segmented bind:value={boardTab} options={[{ id: "month", label: t("This month") }, { id: "all", label: t("All time") }]} />
        </div>
        {#if list.length === 0}
          <div class="row dim">{boardTab === "month" ? t("Nobody yet this month. Be the first!") : t("Nobody yet. Be the first!")}</div>
        {:else}
          {#each list as e (e.rank + e.name)}
            <div class="row" class:me={e.me}>
              <span class="rank" class:top={boardTab === "month" && e.rank <= board.winners}>{e.rank}</span>
              <span class="grow" class:anon={!e.name && !e.me}>{e.me ? (e.name ? t("%1 (you)", e.name) : t("You")) : e.name || t("Someone")}</span>
              <span class="dim">{friends(e.n)}</span>
            </div>
          {/each}
        {/if}
        {#if board.me}
          {@const me = board.me}
          <div class="row">
            <span class="grow">{t("Show my name")}<span class="sub">{me.show ? t("Shown as \"%1\".", me.name) : t("Off: you are listed without a name.")}</span></span>
            {#if me.show}<button class="btn small" onclick={() => ((name = me.name), (naming = true))}>{t("Change my name")}</button>{/if}
            <Switch checked={me.show} onchange={(v) => setShow(v)} />
          </div>
        {/if}
      {/if}
    </div>
    {#if board?.me}
      {@const me = board.me}
      {@const rank = boardTab === "month" ? me.rankMonth : me.rankAll}
      {@const n = boardTab === "month" ? me.month : me.all}
      <p class="note">
        {rank > 0 ? t("Your place: #%1, with %2.", String(rank), friends(n)) : t("Invite a friend to get on the leaderboard.")}
        {#if board.lastMonth && board.lastTop.length}
          {t("Winners of %1: %2", monthName(board.lastMonth), board.lastTop.map((e) => e.name || t("someone")).join(", "))}
        {/if}
      </p>
    {/if}

    {#if s.invited}
      <p class="note top">
        {#if s.validated}{t("Your own invitation counted: %1 extra days of Premium.", String(s.inviteeDays))}
        {:else}{t("You were invited: your %1 extra days come after %2 different days of use with a network connected (day %3).", String(s.inviteeDays), String(s.needDays), String(Math.min(s.daysUsed, s.needDays)))}{/if}
      </p>
    {:else if s.canEnterCode}
      <div class="group spaced">
        {#if !entering}
          <button class="row clickable full" onclick={() => (entering = true)}><span class="grow">{t("I have an invitation code")}</span><span class="dim"><CaretRight size={14} /></span></button>
        {:else}
          <div class="row">
            <input class="field mono grow" placeholder="ABCD-1234" bind:value={code} onkeydown={(e) => e.key === "Enter" && useCode()} />
            <button class="btn" disabled={codeBusy || code.trim().length < 4} onclick={useCode}>{codeBusy ? "…" : t("Use")}</button>
          </div>
        {/if}
      </div>
      {#if codeMsg}<p class="note" class:okc={codeMsg.ok} class:err={!codeMsg.ok}>{codeMsg.text}</p>{/if}
    {/if}

    <p class="fine">
      {t("If you pay a subscription, the days you earn move your next payment back instead.")}
      {t("Days earned in advance are limited to %1. Past it, invitations bring days again once the stock goes down.", String(s.capDays))}
      {t("Free and earned days are a free benefit with no cash value. The programme can change or end at any time; nothing is promised for life.")}
      {#if s.terms}<button class="link" onclick={() => open(s.terms)}>{t("Terms of the programme")}</button>{/if}
    </p>
  {/if}
</div>

{#if naming}
  <Modal onclose={() => (naming = false)} width={400} title={t("Your name on the leaderboard")}>
    <p class="dim">{t("Everyone can see it. 2 to 20 letters or digits, no links.")}</p>
    <input class="field" maxlength="20" bind:value={name} onkeydown={(e) => e.key === "Enter" && referral.nameOk(name) && setShow(true, name)} />
    <div class="actions">
      <button class="btn" onclick={() => (naming = false)}>{t("Cancel")}</button>
      <button class="btn primary" disabled={!referral.nameOk(name)} onclick={() => setShow(true, name)}>{t("Show me")}</button>
    </div>
  </Modal>
{/if}

<style>
  .invite {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .center {
    display: flex;
    gap: 10px;
    align-items: center;
    justify-content: center;
    padding: 50px 10px;
  }
  .deal {
    margin: 2px 2px 8px;
    color: var(--text-2);
    font-size: 13.5px;
    max-width: 520px;
  }
  .mono {
    font-family: ui-monospace, "SF Mono", "Cascadia Code", monospace;
    font-size: 12px;
  }
  .num {
    width: 22px;
    height: 22px;
    border-radius: 50%;
    display: flex;
    align-items: center;
    justify-content: center;
    flex-shrink: 0;
    font-size: 12px;
    font-weight: 600;
    color: var(--blue);
    background: color-mix(in srgb, var(--blue) 12%, transparent);
  }
  .ok {
    color: var(--green);
    font-size: 12px;
  }
  .small {
    font-size: 12px;
  }
  .meter {
    width: 80px;
    height: 3px;
    border-radius: 2px;
    background: var(--fill-strong);
    overflow: hidden;
  }
  .meter i {
    display: block;
    height: 100%;
    background: var(--blue);
  }
  .note {
    margin: 2px 14px 4px;
    font-size: 12px;
    color: var(--text-2);
  }
  .note.top {
    margin-top: 14px;
  }
  .note.okc {
    color: var(--green);
  }
  .note.err {
    color: var(--red);
  }
  .spaced {
    margin-top: 14px;
  }
  .full {
    width: 100%;
    text-align: left;
  }
  .rank {
    width: 22px;
    flex-shrink: 0;
    font-weight: 600;
    font-size: 13px;
    color: var(--text-2);
  }
  .rank.top {
    color: var(--blue);
  }
  .anon {
    font-style: italic;
  }
  .row.me {
    background: color-mix(in srgb, var(--blue) 8%, transparent);
  }
  .sub {
    display: block;
    font-size: 12px;
    color: var(--text-2);
  }
  .fine {
    margin: 14px 14px 0;
    font-size: 11.5px;
    color: var(--text-3);
  }
  .link {
    color: var(--blue);
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    margin-top: 12px;
  }
</style>
