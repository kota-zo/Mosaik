<script lang="ts">
  // The transcription models (TranscriptModelsSheet on Android): which to use, their weight,
  // what suits this computer, and the language. Shown in Settings and when a voice message
  // is first turned into text.
  import { onMount } from "svelte";
  import { systemLocale, t } from "../i18n";
  import { app } from "../state/app.svelte";
  import { MODEL_TEXT, transcripts as tr } from "../state/transcripts.svelte";
  import Segmented from "../ui/Segmented.svelte";
  import Spinner from "../ui/Spinner.svelte";

  onMount(() => {
    tr.refresh();
  });

  const mb = (n: number) => `${Math.round(n / 1_000_000)} Mo`;

  let mine = $derived((systemLocale || "en").slice(0, 2));
  const languageName = (code: string) => {
    try {
      const s = new Intl.DisplayNames([systemLocale || "en"], { type: "language" }).of(code) ?? code;
      return s.charAt(0).toUpperCase() + s.slice(1);
    } catch {
      return code;
    }
  };
  let languages = $derived([{ id: "", label: t("Found automatically") }, ...(mine !== "en" ? [{ id: mine, label: languageName(mine) }] : []), { id: "en", label: languageName("en") }]);

  function setLanguage(v: string) {
    app.prefs.transcribeLanguage = v;
    app.savePrefs();
  }
</script>

<div class="tm">
  {#if tr.supported === false}
    <p class="note warn">{t("This computer's processor is too old to run the models.")}</p>
  {/if}
  <div class="list">
    {#each tr.models as m (m.id)}
      {@const dl = tr.downloading && (tr.downloading.id === m.id || !tr.downloading.id) ? tr.downloading : null}
      <div class="model" class:chosen={tr.chosen === m.id}>
        <div class="txt">
          <b>
            {t(MODEL_TEXT[m.id][0])}
            {#if tr.chosen === m.id}<span class="tag on">{t("Chosen")}</span>{:else if tr.recommended === m.id}<span class="tag">{t("Recommended")}</span>{/if}
          </b>
          <span class="sub">{t(MODEL_TEXT[m.id][1])} · {mb(m.size)}</span>
          {#if dl && dl.id === m.id}
            <div class="bar"><i style:width="{Math.round(dl.progress * 100)}%"></i></div>
          {/if}
        </div>
        {#if dl && dl.id === m.id}
          <button class="btn" onclick={() => tr.cancel()}>{t("Cancel")}</button>
        {:else if m.here}
          {#if tr.chosen !== m.id}<button class="btn" onclick={() => tr.choose(m.id)}>{t("Use")}</button>{/if}
          <button class="btn danger" onclick={() => tr.remove(m.id)}>{t("Remove")}</button>
        {:else}
          <button class="btn primary" disabled={!!tr.downloading || tr.supported === false} onclick={() => tr.download(m.id)}>
            {#if tr.downloading && !tr.downloading.id}<Spinner size={14} />{:else}{t("Download")}{/if}
          </button>
        {/if}
      </div>
    {/each}
  </div>
  {#if tr.downloadError}<p class="note warn">{tr.downloadError}</p>{/if}
  <div class="lang">
    <span>{t("Language")}</span>
    <Segmented value={app.prefs.transcribeLanguage} options={languages} onchange={setLanguage} />
  </div>
  <p class="note">{t("Everything happens on this computer: no sound and no text leaves it. Only the model is downloaded, once, from Hugging Face.")}</p>
</div>

<style>
  .tm {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  .list {
    display: flex;
    flex-direction: column;
    border-radius: 12px;
    background: var(--card);
    overflow: hidden;
  }
  .model {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 11px 14px;
  }
  .model + .model {
    border-top: 0.5px solid var(--separator);
  }
  .txt {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .txt b {
    font-weight: 600;
    font-size: 13.5px;
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .sub {
    font-size: 12px;
    color: var(--text-2);
  }
  .tag {
    font-size: 10.5px;
    font-weight: 600;
    padding: 1px 7px;
    border-radius: 8px;
    background: var(--fill);
    color: var(--text-2);
  }
  .tag.on {
    background: var(--blue);
    color: #fff;
  }
  .bar {
    height: 4px;
    border-radius: 2px;
    background: var(--fill);
    margin-top: 4px;
    overflow: hidden;
  }
  .bar i {
    display: block;
    height: 100%;
    background: var(--blue);
    transition: width 0.3s;
  }
  .btn.danger {
    color: var(--red);
  }
  .lang {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 8px 14px;
    border-radius: 12px;
    background: var(--card);
    font-size: 13.5px;
  }
  .note {
    margin: 0;
    font-size: 12px;
    color: var(--text-2);
  }
  .note.warn {
    color: var(--orange);
  }
</style>
