<script lang="ts">
  // "Invite friends" (Android's InviteScreen): the deal in plain words (free Premium), one big
  // button to copy the invitation, the steps for both sides as the server counts them, each
  // friend's progress, and the leaderboard.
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
  import Gift from "phosphor-svelte/lib/Gift";
  import Copy from "phosphor-svelte/lib/Copy";
  import LinkSimple from "phosphor-svelte/lib/LinkSimple";
  import Trophy from "phosphor-svelte/lib/Trophy";
  import CheckCircle from "phosphor-svelte/lib/CheckCircle";

  let loading = $state(!referral.known);
  let board = $state<Board | null>(null);
  let boardError = $state("");
  let boardTab = $state("month");
  let code = $state("");
  let codeMsg = $state<{ ok: boolean; text: string } | null>(null);
  let codeBusy = $state(false);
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
    <div class="hero">
      <div class="gift"><Gift size={34} weight="fill" /></div>
      <h2>{t("Free Premium: invite friends")}</h2>
      <p>{t("You get %1 days of Premium for each friend who uses Mosaik. Your friend gets %2 days too.", String(s.referrerDays), String(s.inviteeDays))}</p>
      <button class="btn primary big share" onclick={copyMessage}><Copy size={17} weight="bold" /> {t("Copy my invitation")}</button>
      <div class="linkrow">
        <LinkSimple size={14} />
        <span class="ellipsis mono">{s.link}</span>
        <button class="btn small" onclick={copyLink}>{t("Copy link")}</button>
      </div>
      {#if s.until > Date.now()}
        <div class="until"><CheckCircle size={15} weight="fill" /> {t("You have free Premium until %1.", longDate(s.until))}</div>
      {/if}
    </div>

    <div class="section-title">{t("How it works")}</div>
    <ol class="steps">
      <li>{t("Share your link with a friend.")}</li>
      <li>{t("Your friend installs Mosaik from the link and opens it.")}</li>
      <li>{t("They connect a network: WhatsApp, Instagram, Telegram…")}</li>
      <li>{t("They use Mosaik on %1 different days.", String(s.needDays))}</li>
      <li>{t("That's it: you get %1 days of Premium, they get %2 days. It's automatic.", String(s.referrerDays), String(s.inviteeDays))}</li>
    </ol>

    <div class="section-title">{t("Your friends")}</div>
    <div class="group">
      {#if s.friends.length === 0}
        <div class="row dim">{t("No friends invited yet. Your first one is a share away!")}</div>
      {:else}
        <div class="row sub">{t("%1 counted, %2 on the way. You earned %3 days of Premium.", String(s.ok), String(s.pending), String(s.earned))}</div>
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

    {#if s.invited}
      <p class="note">
        {#if s.validated}{t("Your own invitation counted: %1 extra days of Premium.", String(s.inviteeDays))}
        {:else}{t("You were invited: your %1 extra days come after %2 different days of use with a network connected (day %3).", String(s.inviteeDays), String(s.needDays), String(Math.min(s.daysUsed, s.needDays)))}{/if}
      </p>
    {:else if s.canEnterCode}
      <div class="section-title">{t("I have an invitation code")}</div>
      <div class="coderow">
        <input class="field mono" placeholder="ABCD-1234" bind:value={code} onkeydown={(e) => e.key === "Enter" && useCode()} />
        <button class="btn" disabled={codeBusy || code.trim().length < 4} onclick={useCode}>{codeBusy ? "…" : t("Use")}</button>
      </div>
      {#if codeMsg}<p class="note" class:okc={codeMsg.ok} class:err={!codeMsg.ok}>{codeMsg.text}</p>{/if}
    {/if}

    <div class="section-title"><Trophy size={13} weight="fill" /> {t("Top inviters")}</div>
    <div class="group">
      {#if boardError}
        <div class="row dim">{boardError} <button class="btn small" onclick={loadBoard}>{t("Retry")}</button></div>
      {:else if !board}
        <div class="row dim"><Spinner size={14} /> {t("Loading…")}</div>
      {:else}
        {#if board.winners > 0}
          <div class="row prize">
            {board.bonusDays === 30 || board.bonusDays === 0
              ? t("Top %1 of the month win 1 month of Premium!", String(board.winners))
              : t("Top %1 of the month win %2 days of Premium!", String(board.winners), String(board.bonusDays))}
          </div>
        {/if}
        <div class="row">
          <Segmented bind:value={boardTab} options={[{ id: "month", label: t("This month") }, { id: "all", label: t("All time") }]} />
        </div>
        {#if list.length === 0}
          <div class="row dim">{boardTab === "month" ? t("Nobody yet this month. Be the first!") : t("Nobody yet. Be the first!")}</div>
        {:else}
          {#each list as e (e.rank + e.name)}
            <div class="row" class:me={e.me}>
              <span class="rank" class:gold={e.rank === 1} class:silver={e.rank === 2} class:bronze={e.rank === 3}>{e.rank}</span>
              <span class="grow">{e.me ? (e.name ? t("%1 (you)", e.name) : t("You")) : e.name || t("Someone")}</span>
              <span class="dim">{friends(e.n)}</span>
            </div>
          {/each}
        {/if}
        {#if board.me}
          {@const me = board.me}
          {@const rank = boardTab === "month" ? me.rankMonth : me.rankAll}
          {@const n = boardTab === "month" ? me.month : me.all}
          <div class="row sub">{rank > 0 ? t("Your place: #%1, with %2.", String(rank), friends(n)) : t("Invite a friend to get on the leaderboard.")}</div>
          {#if board.lastMonth && board.lastTop.length}
            <div class="row sub">{t("Winners of %1: %2", monthName(board.lastMonth), board.lastTop.map((e) => e.name || t("someone")).join(", "))}</div>
          {/if}
          <div class="row">
            <span class="grow">{t("Show my name")}<span class="sub">{me.show ? t("Shown as \"%1\".", me.name) : t("Off: you are listed without a name.")}</span></span>
            {#if me.show}<button class="btn small" onclick={() => ((name = me.name), (naming = true))}>{t("Change my name")}</button>{/if}
            <Switch checked={me.show} onchange={(v) => setShow(v)} />
          </div>
        {/if}
      {/if}
    </div>

    <p class="fine">
      {t("Days earned in advance are limited to %1. Past it, invitations bring days again once the stock goes down.", String(s.capDays))}
      {t("If you pay a subscription, the days you earn move your next payment back instead.")}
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
  .hero {
    display: flex;
    flex-direction: column;
    align-items: center;
    text-align: center;
    gap: 8px;
    padding: 26px 20px 20px;
    border-radius: 20px;
    background:
      radial-gradient(120% 100% at 0% 0%, color-mix(in srgb, #ff9500 22%, transparent), transparent 60%),
      radial-gradient(120% 100% at 100% 100%, color-mix(in srgb, #ff2d55 20%, transparent), transparent 60%),
      var(--card);
    border: 0.5px solid var(--glass-border);
  }
  .gift {
    width: 62px;
    height: 62px;
    border-radius: 20px;
    display: flex;
    align-items: center;
    justify-content: center;
    color: #fff;
    background: linear-gradient(135deg, #ff9500, #ff2d55);
    box-shadow: 0 8px 22px color-mix(in srgb, #ff2d55 35%, transparent);
  }
  .hero h2 {
    margin: 6px 0 0;
    font-family: var(--font-display);
    font-size: 21px;
  }
  .hero p {
    margin: 0;
    max-width: 440px;
    color: var(--text-2);
    font-size: 13.5px;
  }
  .share {
    margin-top: 8px;
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 10px 22px;
    font-size: 14px;
  }
  .linkrow {
    display: flex;
    align-items: center;
    gap: 8px;
    max-width: 100%;
    padding: 4px 4px 4px 12px;
    border-radius: 99px;
    background: var(--fill);
    color: var(--text-2);
    font-size: 12px;
  }
  .mono {
    font-family: ui-monospace, "SF Mono", "Cascadia Code", monospace;
  }
  .until {
    display: flex;
    align-items: center;
    gap: 6px;
    color: var(--green);
    font-weight: 600;
    font-size: 12.5px;
  }
  .steps {
    margin: 0;
    padding: 4px 0 4px 22px;
    display: flex;
    flex-direction: column;
    gap: 6px;
    color: var(--text);
  }
  .steps li::marker {
    color: var(--orange);
    font-weight: 700;
  }
  .ok {
    color: var(--green);
    font-weight: 600;
    font-size: 12px;
  }
  .small {
    font-size: 12px;
  }
  .meter {
    width: 80px;
    height: 6px;
    border-radius: 3px;
    background: var(--fill-strong);
    overflow: hidden;
  }
  .meter i {
    display: block;
    height: 100%;
    background: var(--orange);
  }
  .note {
    margin: 4px 2px;
    font-size: 12.5px;
    color: var(--text-2);
  }
  .note.okc {
    color: var(--green);
  }
  .note.err {
    color: var(--red);
  }
  .coderow {
    display: flex;
    gap: 8px;
  }
  .coderow .field {
    flex: 1;
    text-transform: uppercase;
  }
  .prize {
    font-weight: 600;
    color: var(--orange);
  }
  .rank {
    width: 24px;
    height: 24px;
    border-radius: 50%;
    display: flex;
    align-items: center;
    justify-content: center;
    font-weight: 700;
    font-size: 12px;
    background: var(--fill);
  }
  .rank.gold {
    background: #ffd60a;
    color: #4a3b00;
  }
  .rank.silver {
    background: #d1d1d6;
    color: #333;
  }
  .rank.bronze {
    background: #d9a066;
    color: #3d2400;
  }
  .row.me {
    background: color-mix(in srgb, var(--blue) 10%, transparent);
  }
  .sub {
    display: block;
    font-size: 12px;
    color: var(--text-2);
  }
  .fine {
    margin: 10px 2px 0;
    font-size: 11.5px;
    color: var(--text-3);
  }
  .link {
    color: var(--blue);
    text-decoration: underline;
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    margin-top: 12px;
  }
</style>
