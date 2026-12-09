<script>
  // Desktop and computer control: the [computer_use] and [desktop] keys.
  import { t } from '../i18n.js';
  import SettingsPage from './SettingsPage.svelte';
</script>

<SettingsPage only={['computer_use', 'desktop']} title={$t('Computer use')} />
