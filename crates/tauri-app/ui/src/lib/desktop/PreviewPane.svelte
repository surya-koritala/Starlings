<script>
  // A preview pane: a page served on this computer, or an HTML or SVG file,
  // in a sandboxed frame. The desktop embeds local addresses and reads
  // files by path; the web dashboard's content policy allows no other
  // origin in a frame, so it links to addresses and previews chosen files.
  import { invoke } from '@tauri-apps/api/core';
  import { isDesktop } from '../backend.js';
  import { t } from '../i18n.js';
  import { previewTarget } from './preview.js';

  export let target = '';

  const desktop = isDesktop();
  let shown = null; // { kind: 'url' | 'file' | 'link', value, title }
  let failure = '';
  let generation = 0;

  async function open() {
    failure = '';
    const parsed = previewTarget(target);
    if (!parsed) { shown = null; failure = target.trim() ? $t('desktop.preview.only_local') : ''; return; }
    if (parsed.kind === 'url') {
      shown = { kind: desktop ? 'url' : 'link', value: parsed.value, title: parsed.value };
    } else if (!desktop) {
      shown = null;
      failure = $t('desktop.preview.web_path');
    } else {
      try {
        const file = await invoke('preview_file', { path: parsed.value });
        shown = { kind: 'file', value: file.content, title: file.path };
      } catch (error) {
        shown = null;
        failure = String(error);
      }
    }
    generation += 1;
  }

  async function choose(event) {
    const file = event.currentTarget.files?.[0];
    if (!file) return;
    failure = '';
    shown = { kind: 'file', value: await file.text(), title: file.name };
    generation += 1;
  }
</script>

<section class="preview" aria-labelledby="preview-heading">
  <h2 id="preview-heading">{$t('desktop.preview.title')}</h2>
  <form on:submit|preventDefault={open}>
    <label for="preview-target" class="visually-hidden">{$t('desktop.preview.address')}</label>
    <input id="preview-target" bind:value={target} placeholder={$t('desktop.preview.placeholder')} spellcheck="false" autocomplete="off" />
    <button type="submit">{shown ? $t('desktop.preview.reload') : $t('desktop.preview.open')}</button>
    <label class="file">
      <span>{$t('desktop.preview.choose_file')}</span>
      <input type="file" accept=".html,.htm,.svg,text/html,image/svg+xml" on:change={choose} />
    </label>
  </form>
  {#if failure}<p role="alert" class="error">{failure}</p>{/if}
  {#if !shown}
    {#if !failure}<p class="muted">{$t('desktop.preview.empty')}</p>{/if}
  {:else if shown.kind === 'link'}
    <p>{$t('desktop.preview.web_link')}<a href={shown.value} target="_blank" rel="noopener noreferrer">{shown.value}</a></p>
  {:else}
    {#key generation}
      {#if shown.kind === 'url'}
        <iframe title={$t('desktop.preview.frame', { target: shown.title })} src={shown.value} sandbox="allow-scripts allow-forms allow-same-origin"></iframe>
      {:else}
        <iframe title={$t('desktop.preview.frame', { target: shown.title })} srcdoc={shown.value} sandbox="allow-scripts"></iframe>
      {/if}
    {/key}
  {/if}
</section>

<style>
  .preview { display: flex; flex-direction: column; gap: 0.5rem; height: 100%; min-height: 0; padding: 0.75rem; }
  h2 { margin: 0; font-size: 1rem; }
  form { display: flex; gap: 0.5rem; flex-wrap: wrap; align-items: center; }
  form > input { flex: 1 1 14rem; min-width: 0; min-height: 44px; padding: 0.4rem 0.6rem; border-radius: 6px; border: 1px solid var(--border-strong, #66667a); background: var(--surface, #1a1a2e); color: inherit; }
  button, .file { min-height: 44px; min-width: 44px; padding: 0.4rem 0.9rem; border-radius: 6px; border: 1px solid var(--border, #3a3a5c); background: var(--surface-2, #262640); color: inherit; cursor: pointer; display: inline-flex; align-items: center; }
  .file input { position: absolute; width: 1px; height: 1px; opacity: 0; }
  .file:focus-within { outline: 3px solid #facc15; outline-offset: 3px; }
  iframe { flex: 1; min-height: 12rem; width: 100%; border: 1px solid var(--border, #3a3a5c); border-radius: 6px; background: white; }
  .muted { color: var(--muted, #a7a7b8); }
  .error { color: var(--danger, #fca5a5); }
  a { color: #9dccff; }
</style>
