<script>
  // How the app looks and speaks: theme, font, text size, background,
  // language, voice, the backend it talks to, and (on the desktop) the
  // tray, notifications, keys and updates.
  import { call, isDesktop, remoteBackend, setRemoteBackend } from '../backend.js';
  import { LANGUAGES, locale, setLocale, t } from '../i18n.js';
  import { FONTS, SIZES, THEMES, appearance } from '../theme.js';
  import { canListen, canSpeak, speak, voicePrefs } from '../voice.js';
  import DesktopPrefs from '../desktop/DesktopPrefs.svelte';

  let error = '';
  let notice = '';
  let saveLanguage = true;
  let remote = remoteBackend() ?? { url: '', token: '' };
  let voices = canSpeak() ? speechSynthesis.getVoices() : [];
  if (canSpeak()) speechSynthesis.onvoiceschanged = () => { voices = speechSynthesis.getVoices(); };

  async function chooseLanguage(event) {
    const code = await setLocale(event.target.value);
    if (saveLanguage) {
      try { await call('config_set', { key: 'language', value: code }); } catch (failure) { error = String(failure); return; }
    }
    notice = $t('Language changed.');
  }

  function connect() {
    try {
      setRemoteBackend(remote.url.trim() ? { url: remote.url.trim(), token: remote.token.trim() } : null);
      location.reload();
    } catch (failure) { error = String(failure.message ?? failure); }
  }

  function disconnect() { setRemoteBackend(null); location.reload(); }
</script>

<section class="pg" aria-labelledby="prefs-heading">
  <header class="pg-head"><h1 id="prefs-heading">{$t('Preferences')}</h1></header>
  {#if error}<p class="pg-error" role="alert">{error}</p>{/if}
  {#if notice}<p class="pg-notice" role="status">{notice}</p>{/if}

  <h2 id="appearance-heading">{$t('Appearance')}</h2>
  <div class="pg-form" role="group" aria-labelledby="appearance-heading">
    <label for="pref-theme">{$t('Theme')}</label>
    <select id="pref-theme" class="pg-input" bind:value={$appearance.theme}>
      {#each THEMES as theme}<option value={theme}>{$t(`theme.${theme}`)}</option>{/each}
    </select>
    <label for="pref-font">{$t('Font')}</label>
    <select id="pref-font" class="pg-input" bind:value={$appearance.font}>
      {#each Object.keys(FONTS) as font}<option value={font}>{$t(`font.${font}`)}</option>{/each}
    </select>
    <label for="pref-size">{$t('Text size')}</label>
    <select id="pref-size" class="pg-input" bind:value={$appearance.size}>
      {#each Object.keys(SIZES) as size}<option value={size}>{$t(`size.${size}`)}</option>{/each}
    </select>
    <label class="pg-check"><input type="checkbox" bind:checked={$appearance.particles} /> {$t('Moving stars in the background')}</label>
  </div>

  <h2 id="language-heading">{$t('Language')}</h2>
  <div class="pg-form" role="group" aria-labelledby="language-heading">
    <label for="pref-language">{$t('Interface language')}</label>
    <select id="pref-language" class="pg-input" value={$locale} on:change={chooseLanguage}>
      {#each LANGUAGES as [code, name]}<option value={code} lang={code}>{name}</option>{/each}
    </select>
    <label class="pg-check"><input type="checkbox" bind:checked={saveLanguage} /> {$t('Also use it in the terminal (the language key of the configuration)')}</label>
    {#if $locale !== 'en'}<p class="pg-muted wide">{$t('This translation was drafted by machine and awaits review by a native speaker.')}</p>{/if}
  </div>

  <h2 id="voice-heading">{$t('Voice')}</h2>
  <div class="pg-form" role="group" aria-labelledby="voice-heading">
    {#if canSpeak()}
      <label class="pg-check"><input type="checkbox" bind:checked={$voicePrefs.readAloud} /> {$t('Read answers aloud')}</label>
      <label for="pref-voice">{$t('Voice')}</label>
      <select id="pref-voice" class="pg-input" bind:value={$voicePrefs.voice}>
        <option value="">{$t('System default')}</option>
        {#each voices as item}<option value={item.name}>{item.name} ({item.lang})</option>{/each}
      </select>
      <label for="pref-rate">{$t('Speed')}</label>
      <input id="pref-rate" type="range" min="0.5" max="2" step="0.1" bind:value={$voicePrefs.rate} />
      <div class="pg-toolbar"><button class="pg-btn" on:click={() => speak($t('This is how answers sound.'), { language: $locale, rate: $voicePrefs.rate, voice: $voicePrefs.voice })}>{$t('Try it')}</button></div>
    {:else}
      <p class="pg-muted wide">{$t('This browser cannot read aloud.')}</p>
    {/if}
    <p class="pg-muted wide">{canListen() ? $t('The microphone button in the chat turns speech into a message.') : $t('This browser cannot listen; voice input needs a browser with speech recognition.')}</p>
  </div>

  {#if isDesktop() || remoteBackend()}
  <h2 id="backend-heading">{$t('Backend')}</h2>
  <form class="pg-form" aria-labelledby="backend-heading" on:submit|preventDefault={connect}>
    <p class="pg-muted wide">{$t('The app runs its own backend on this machine, or uses a starlings-server elsewhere (a server, a cloud machine, or one reached over SSH port forwarding).')}</p>
    <label for="remote-url">{$t('Server address')}</label>
    <input id="remote-url" class="pg-input" type="url" placeholder="https://agent.example.com" bind:value={remote.url} />
    <label for="remote-token">{$t('Token')}</label>
    <input id="remote-token" class="pg-input" type="password" autocomplete="off" bind:value={remote.token} />
    <div class="pg-toolbar">
      <button class="pg-btn primary">{$t('Connect')}</button>
      {#if remoteBackend()}<button type="button" class="pg-btn" on:click={disconnect}>{$t('Use the local backend')}</button>{/if}
    </div>
    {#if remoteBackend()}<p class="pg-notice wide">{$t('Connected to {url}.', { url: remoteBackend().url })}</p>{/if}
  </form>
  {/if}

  <DesktopPrefs />
</section>

<style>
  .wide { grid-column: 1 / -1; margin: 0; }
</style>
