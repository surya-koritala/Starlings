<script>
  // Files under the workspace, data and configuration directories (and the
  // configured extra roots): browse, read, edit, upload, download, create
  // folders and delete, as far as [dashboard] files_writable allows.
  import { onMount } from 'svelte';
  import { call } from '../backend.js';
  import { t } from '../i18n.js';
  import { bytes, download, shortTime, toBase64 } from './util.js';

  let roots = [];
  let root = 'workspace';
  let path = '';
  let listing = null;
  let open = null;
  let text = '';
  let error = '';
  let notice = '';
  let folder = '';
  let busy = false;
  let upload;

  $: crumbs = path ? path.split('/') : [];
  const join = name => (path ? `${path}/${name}` : name);

  async function load(next = path) {
    try {
      listing = await call('files', { root, path: next });
      path = listing.path;
      error = '';
    } catch (failure) { error = String(failure); }
  }

  async function openFile(entry) {
    if (entry.dir) { open = null; await load(join(entry.name)); return; }
    try {
      const file = await call('file_read', { root, path: join(entry.name) });
      open = { ...file, path: join(entry.name) };
      text = file.text ?? '';
      error = '';
    } catch (failure) { error = String(failure); }
  }

  async function run(command, args, message) {
    busy = true;
    try {
      await call(command, { root, ...args });
      notice = message;
      error = '';
      await load();
    } catch (failure) { error = String(failure); } finally { busy = false; }
  }

  const save = () => run('file_write', { path: open.path, text }, $t('Saved {name}.', { name: open.name }));
  const mkdir = async () => { if (folder.trim()) { await run('file_mkdir', { path: join(folder.trim()) }, $t('Folder {name} created.', { name: folder.trim() })); folder = ''; } };

  async function remove(entry) {
    if (!confirm($t('Delete {name}?', { name: entry.name }))) return;
    if (open?.path === join(entry.name)) open = null;
    await run('file_delete', { path: join(entry.name) }, $t('{name} deleted.', { name: entry.name }));
  }

  async function uploaded(event) {
    for (const file of event.target.files ?? []) {
      await run('file_write', { path: join(file.name), base64: toBase64(await file.arrayBuffer()) }, $t('Uploaded {name}.', { name: file.name }));
    }
    event.target.value = '';
  }

  function save_as(file) {
    if (file.base64) download(file.name, 'application/octet-stream', file.base64, true);
    else download(file.name, 'text/plain', file.text);
  }

  async function switchRoot() { path = ''; open = null; await load(''); }

  onMount(async () => {
    try { roots = await call('file_roots'); } catch (failure) { error = String(failure); }
    await load('');
  });
</script>

<section class="pg" aria-labelledby="files-heading">
  <header class="pg-head">
    <h1 id="files-heading">{$t('Files')}</h1>
    <div class="pg-toolbar">
      <label for="files-root">{$t('Root')}</label>
      <select id="files-root" class="pg-input" bind:value={root} on:change={switchRoot}>
        {#each roots as item}<option value={item.name}>{item.name}</option>{/each}
      </select>
    </div>
  </header>
  {#if error}<p class="pg-error" role="alert">{error}</p>{/if}
  {#if notice}<p class="pg-notice" role="status">{notice}</p>{/if}
  {#if listing}
    <nav aria-label={$t('Folder path')} class="pg-toolbar">
      <button class="pg-btn" on:click={() => load('')}>{listing.root}</button>
      {#each crumbs as crumb, index}
        <span aria-hidden="true">/</span>
        <button class="pg-btn" on:click={() => load(crumbs.slice(0, index + 1).join('/'))}>{crumb}</button>
      {/each}
    </nav>
    {#if listing.writable}
      <div class="pg-toolbar">
        <label class="visually-hidden" for="files-folder">{$t('New folder name')}</label>
        <input id="files-folder" class="pg-input" placeholder={$t('New folder name')} bind:value={folder} on:keydown={event => event.key === 'Enter' && mkdir()} />
        <button class="pg-btn" disabled={busy || !folder.trim()} on:click={mkdir}>{$t('Create folder')}</button>
        <button class="pg-btn" disabled={busy} on:click={() => upload.click()}>{$t('Upload files')}</button>
        <input type="file" multiple hidden bind:this={upload} on:change={uploaded} />
      </div>
    {:else}
      <p class="pg-muted">{$t('This page is read-only ([dashboard] files_writable = false).')}</p>
    {/if}
    <table class="pg-table">
      <thead><tr><th scope="col">{$t('Name')}</th><th scope="col">{$t('Size')}</th><th scope="col">{$t('Modified')}</th><th scope="col"><span class="visually-hidden">{$t('Actions')}</span></th></tr></thead>
      <tbody>
        {#if path}<tr><td colspan="4"><button class="link" on:click={() => load(crumbs.slice(0, -1).join('/'))}>.. {$t('(up one folder)')}</button></td></tr>{/if}
        {#each listing.entries as entry (entry.name)}
          <tr>
            <td><button class="link" on:click={() => openFile(entry)}>{entry.dir ? '📁' : '📄'} {entry.name}</button></td>
            <td>{entry.dir ? '' : bytes(entry.size)}</td>
            <td>{shortTime(entry.modified)}</td>
            <td>{#if listing.writable}<button class="pg-btn danger" disabled={busy} on:click={() => remove(entry)} aria-label={$t('Delete {name}', { name: entry.name })}>{$t('Delete')}</button>{/if}</td>
          </tr>
        {:else}
          <tr><td colspan="4" class="pg-muted">{$t('This folder is empty.')}</td></tr>
        {/each}
      </tbody>
    </table>
    {#if open}
      <section aria-labelledby="file-open-heading">
        <div class="pg-head">
          <h2 id="file-open-heading">{open.path} <span class="pg-muted">{bytes(open.size)}</span></h2>
          <div class="pg-toolbar">
            <button class="pg-btn" on:click={() => save_as(open)}>{$t('Download')}</button>
            {#if listing.writable && !open.base64}<button class="pg-btn primary" disabled={busy || text === open.text} on:click={save}>{$t('Save')}</button>{/if}
            <button class="pg-btn" on:click={() => (open = null)}>{$t('Close')}</button>
          </div>
        </div>
        {#if open.base64}
          <p class="pg-muted">{$t('A binary file; download it to open it.')}</p>
        {:else}
          <label class="visually-hidden" for="file-text">{$t('Contents of {name}', { name: open.name })}</label>
          <textarea id="file-text" class="pg-input editor" rows="18" readonly={!listing.writable} bind:value={text}></textarea>
        {/if}
      </section>
    {/if}
  {:else if !error}
    <p>{$t('Loading…')}</p>
  {/if}
</section>

<style>
  .link { background: none; border: 0; color: inherit; cursor: pointer; padding: 0.2rem 0; text-align: left; font: inherit; }
  .link:hover { text-decoration: underline; }
  .editor { width: 100%; }
</style>
