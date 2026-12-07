<script lang="ts">
  // Instagram's notes (the short texts above its inbox), next to the stories: the ones of the
  // people followed back, and this account's own, to share or delete.
  import { api } from "../engine/models";
  import { mediaSrc } from "../engine/networks";
  import { parse } from "../engine/transport";
  import { t } from "../i18n";
  import { app } from "../state/app.svelte";
  import Avatar from "../ui/Avatar.svelte";
  import Spinner from "../ui/Spinner.svelte";
  import Trash from "phosphor-svelte/lib/Trash";
  import MusicNotes from "phosphor-svelte/lib/MusicNotes";

  let { loginId }: { loginId: string } = $props();

  let notes = $state<any[]>([]);
  let loading = $state(true);
  let mine = $state("");
  let playing: HTMLAudioElement | null = null;

  async function load() {
    loading = true;
    notes = parse<any[]>(await api.instagramNotes(loginId).catch((e) => (app.run(() => Promise.reject(e)), "[]")), []);
    loading = false;
  }
  $effect(() => {
    if (loginId) load();
    return () => playing?.pause();
  });

  async function post() {
    if (!mine.trim()) return;
    const ok = await app.run(() => api.instagramSetNote(loginId, mine.trim()), "✓");
    if (ok !== undefined) {
      mine = "";
      load();
    }
  }
  function play(n: any) {
    playing?.pause();
    if (!n.audio) return;
    playing = new Audio(mediaSrc("remote:" + n.audio));
    playing.currentTime = (n.start_ms ?? 0) / 1000;
    playing.play().catch(() => {});
    setTimeout(() => playing?.pause(), 15000);
  }
</script>

<div class="notes-page">
  <form
    class="new"
    onsubmit={(e) => {
      e.preventDefault();
      post();
    }}
  >
    <input class="field grow" maxlength="60" placeholder={t("Share a thought…")} bind:value={mine} />
    <button class="btn primary" disabled={!mine.trim()}>{t("Share")}</button>
  </form>
  <p class="hint">{t("Notes show for 24 hours to the people you follow back.")}</p>
  {#if loading}
    <div class="center"><Spinner size={22} /></div>
  {:else}
    <div class="grid">
      {#each notes as n (n.id)}
        <div class="note">
          <div class="bubble">
            {#if n.song}<button class="song" onclick={() => play(n)}><MusicNotes size={11} weight="bold" /> {n.song} · {n.artist}</button>{/if}
            {#if n.text}<span>{n.text}</span>{/if}
          </div>
          <Avatar name={n.username} src={n.pic} size={58} />
          <span class="ellipsis name">{n.mine ? t("Your note") : n.username}</span>
          {#if n.mine}<button class="icon-btn" aria-label={t("Delete")} onclick={() => app.run(() => api.instagramDeleteNote(loginId, n.id)).then(load)}><Trash size={14} /></button>{/if}
        </div>
      {:else}
        <div class="center dim">{t("Nothing here yet")}</div>
      {/each}
    </div>
  {/if}
</div>

<style>
  .notes-page {
    max-width: 680px;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .new {
    display: flex;
    gap: 8px;
  }
  .hint {
    margin: 0;
    font-size: 12px;
    color: var(--text-2);
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(110px, 1fr));
    gap: 18px 10px;
    padding-top: 14px;
  }
  .note {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 6px;
    font-size: 12px;
  }
  .bubble {
    background: var(--card);
    border-radius: 14px;
    padding: 6px 10px;
    font-size: 12px;
    max-width: 120px;
    text-align: center;
    box-shadow: var(--shadow-soft);
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .song {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    font-size: 11px;
    color: var(--blue);
  }
  .name {
    max-width: 110px;
  }
  .center {
    display: flex;
    justify-content: center;
    padding: 40px;
    grid-column: 1 / -1;
  }
</style>
