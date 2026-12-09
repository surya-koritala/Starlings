<script>
  // Backups of the database: the [backup] schedule, the backups kept, and
  // one now.
  import { onMount } from 'svelte';
  import { call } from '../backend.js';
  import { t } from '../i18n.js';
  import { bytes, shortTime } from './util.js';
  import SettingsPage from './SettingsPage.svelte';

  let backups = null;
  let error = '';
  let notice = '';
  let busy = false;

  async function load() {
    try { backups = await call('backups'); error = ''; } catch (failure) { error = String(failure); }
  }

  async function now() {
    busy = true;
    try {
      const made = await call('backup_now');
      notice = $t('Backed up to {path}.', { path: made.path });
      await load();
    } catch (failure) { error = String(failure); } finally { busy = false; }
  }

  onMount(load);
</script>

<SettingsPage only={['backup']} title={$t('Backups')}>
  <button slot="actions" class="pg-btn primary" disabled={busy} on:click={now}>{busy ? $t('Backing up…') : $t('Back up now')}</button>
</SettingsPage>
<section class="pg" aria-labelledby="backups-heading">
  <h2 id="backups-heading">{$t('Backups kept')}</h2>
  {#if error}<p class="pg-error" role="alert">{error}</p>{/if}
  {#if notice}<p class="pg-notice" role="status">{notice}</p>{/if}
  {#if backups}
    <p class="pg-muted">{backups.root}</p>
    <table class="pg-table">
      <thead><tr><th scope="col">{$t('Name')}</th><th scope="col">{$t('Size')}</th><th scope="col">{$t('Made')}</th></tr></thead>
      <tbody>
        {#each backups.backups as item (item.name)}
          <tr><th scope="row">{item.name}</th><td>{bytes(item.size)}</td><td>{shortTime(item.modified)}</td></tr>
        {:else}
          <tr><td colspan="3" class="pg-muted">{$t('No backups yet.')}</td></tr>
        {/each}
      </tbody>
    </table>
    <p class="pg-muted">{$t('Restore one with starlingsctl backup-restore while Starlings is stopped (docs/DURABILITY.md).')}</p>
  {/if}
</section>
