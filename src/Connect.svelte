<script>
  import { invoke } from '@tauri-apps/api/core';
  import { tm } from './i18n.js';

  // With `cloud`: that service, or an account that has a problem. Without: choose a service first.
  let { cloud = null, services, changed, start = 'dropbox', check, checking = false, left } = $props();

  const names = $derived([...new Map(services.map((s) => [s.service, s])).values()]);
  // svelte-ignore state_referenced_locally
  let choice = $state(start);
  const service = $derived(cloud ?? names.find((s) => s.service === choice));
  const others = $derived(services.filter((s) => s.connected && s.service === service.service));
  let leaving = $state(null); // the account that may be disconnected
  let busy = $state(false);
  let error = $state('');
  let clientId = $state('');
  let secret = $state('');
  let mail = $state('');
  let password = $state('');
  let code = $state('');
  let files = $state(false);
  // With the key of this app Google only gives the free space, unless the user wants more.
  const google = $derived(service.service === 'drive' && !service.own_key);
  // Storage without an account of its own in the browser: [the name for the app, the text, the kind of field, whether it is needed, an example].
  const fields = {
    webdav: [['url', 'Address', 'url', true, 'https://'], ['user', 'User name', 'text'], ['pass', 'Password', 'password'], ['inside', 'Folder', 'text', false, 'If you only want one']],
    s3: [
      ['access_key_id', 'Access key', 'text', true], ['secret_access_key', 'Secret key', 'password', true], ['inside', 'Bucket', 'text', false, 'bucket/folder'],
      ['region', 'Region', 'text', false, 'eu-west-1'], ['endpoint', 'Address', 'url', false, 'Empty for Amazon'], ['session_token', 'Session token', 'password', false, 'If you have one'],
    ],
    azureblob: [['account', 'Name of the account', 'text', true], ['secret', 'Key or shared access signature', 'password', true], ['inside', 'Container', 'text', false, 'container/folder']],
  };
  let values = $state({});
  const storage = $derived(fields[service.service]);
  // The only one without a sign-in in the browser.
  const mega = $derived(service.service === 'mega');
  const rights = $derived(
    service.service === 'dropbox' ? 'Dropbox has no smaller permission than full access; this app asks for the free space, your mail address and, when you want to clean up, the list of files. It only deletes what you tick.' : google && files ? 'The app sees the names, sizes and dates of your files, not what is in them, and cannot change anything. Google warns that it did not check this app; choose Advanced there to go on.' : google ? 'The app only sees how much room is left and your mail address. It cannot see your files.' : ['box', 'pcloud', 'yandex', 'mega'].includes(service.service) ? `${service.name} has no permission for reading only, so you also allow changes. This app only reads the free space, your mail address and the list of files.` : 'The app asks for permission to read, not to change anything.'
  );

  const help = (page) => invoke('open_help', { page }).catch((e) => (error = tm(e)));

  async function run(command, args) {
    error = '';
    busy = true;
    try {
      await changed(await invoke(command, args));
    } catch (e) {
      error = tm(e);
    } finally {
      busy = false;
    }
  }

  /** From the page of an account with a problem: on to the page to connect it again. */
  async function leave() {
    // This page is gone as soon as the account is.
    const [{ remote, service: id }, next, refresh] = [cloud, left, changed];
    error = '';
    busy = true;
    try {
      await invoke('disconnect_cloud', { id: remote });
      next(id);
      await refresh();
    } catch (e) {
      error = tm(e);
    } finally {
      busy = false;
    }
  }

  function connect(event) {
    event.preventDefault();
    if (storage) {
      const { inside = '', ...others } = $state.snapshot(values);
      const own = storage.map(([key]) => key);
      return run('connect_storage', { id: service.service, inside, values: Object.entries(others).filter(([key]) => own.includes(key)) });
    }
    run('connect_cloud', { id: service.service, key: service.own_key ? [clientId, secret] : null, login: mega ? [mail, password, code] : null, files: google && files });
    password = code = '';
  }
</script>

<div class="page">
  {#if cloud?.connected}
    <div>
      <h1>{cloud.name} cannot be checked</h1>
      {#if cloud.account}<div class="muted">{cloud.account}</div>{/if}
    </div>
    {#if cloud.refused}
      <p>{service.name} no longer accepts the access of this app. Disconnect the account and connect it again.</p>
      <p class="muted">{tm(cloud.error)}</p>
    {:else}
      <p>{tm(cloud.error)}</p>
      <p class="muted">The app keeps trying by itself.</p>
    {/if}
    <div class="row">
      {#if leaving}
        <span>Stop checking this account?</span>
        <button class="button" disabled={busy} onclick={() => (leaving = null)}>No</button>
        <button class="button" disabled={busy} onclick={leave}>Yes, disconnect</button>
      {:else}
        <button class={['button', !cloud.refused && 'primary']} disabled={checking} onclick={check}>{checking ? 'Checking' : 'Check now'}</button>
        <button class={['button', cloud.refused && 'primary']} disabled={checking} onclick={() => (leaving = cloud.remote)}>Disconnect</button>
      {/if}
    </div>
  {:else}
    {#if cloud}
      <h1>Keep an eye on {service.name}</h1>
    {:else}
      <h1>Add a cloud account</h1>
      <div class="choices" role="group" aria-label="Service">
        {#each names as s (s.service)}
          <button class="button" aria-pressed={s.service === choice} disabled={busy} onclick={() => ((choice = s.service), (error = ''))}>{s.name}</button>
        {/each}
      </div>
    {/if}
    {#if !others.length}<p>{#if storage}See what takes up space in your storage, and delete what you do not need any more.{:else}See how much room is left, follow the trend, and get a warning before {service.name} is full and stops syncing.{/if}</p>{/if}
    {#if others.length}
      <section class="note">
        <h2>Already connected</h2>
        <ul class={{ asking: others.some((o) => o.remote === leaving) }}>
          {#each others as o (o.remote)}
            <li class={{ asked: leaving === o.remote }}>
              <span class="who" title={o.account || o.name}>{o.account || o.name}</span>
              {#if leaving === o.remote}
                <span>Stop checking this account?</span>
                <button type="button" class="link" disabled={busy} onclick={() => (leaving = null)}>No</button>
                <button type="button" class="link" disabled={busy} onclick={() => run('disconnect_cloud', { id: o.remote })}>Yes, disconnect</button>
              {:else}
                <button type="button" class="link" disabled={busy} onclick={() => (leaving = o.remote)}>Disconnect</button>
              {/if}
            </li>
          {/each}
        </ul>
        {#if !mega && !storage}<p>Your browser may still be signed in with that account. Sign out of {service.name} there first, or choose the other account on the sign-in page.</p>{/if}
      </section>
    {/if}
    <form class={{ wide: storage }} onsubmit={connect}>
      {#each storage ?? [] as [key, text, type, required, placeholder = ''] (service.service + key)}
        <label>{text}<input {type} {placeholder} autocomplete="off" spellcheck="false" dir="ltr" {required} disabled={busy} bind:value={() => values[key] ?? '', (v) => (values[key] = v)} /></label>
      {/each}
      {#if service.own_key}
        <p>Google asks for a key of your own. You make it once, for free. <button type="button" class="link" onclick={() => help('key')}>How to make one</button></p>
        <label>Client ID<input type="text" autocomplete="off" required disabled={busy} bind:value={clientId} /></label>
        <label>Client secret<input type="password" autocomplete="off" required disabled={busy} bind:value={secret} /></label>
      {/if}
      {#if mega}
        <label>Mail address<input type="email" autocomplete="off" required disabled={busy} bind:value={mail} /></label>
        <label>Password<input type="password" autocomplete="off" required disabled={busy} bind:value={password} /></label>
        <label>Two-step code, if you use one<input type="text" inputmode="numeric" autocomplete="off" disabled={busy} bind:value={code} /></label>
      {/if}
      {#if google}
        <label class="tick"><input type="checkbox" disabled={busy} bind:checked={files} />Also show the files</label>
      {/if}
      <div class="row">
        {#if busy}
          <span role="status">{mega || storage ? 'Signing in.' : 'Finish signing in in your browser.'}</span>
          <button type="button" class="button" onclick={() => invoke('cancel_connect')}>Cancel</button>
        {:else}
          <button class="button primary">Connect {service.name}</button>
        {/if}
      </div>
    </form>
    {#if storage}
      <p class="muted">What you fill in is stored on this computer only. Programs that can read your files can read it too. What you delete in this storage is gone for good; with a key that may only read, nothing can be deleted.</p>
    {:else if mega}
      <p class="muted">MEGA has no sign-in in the browser. The app passes your password on once and does not keep it. What it does keep, on this computer only, gives full access to your account.</p>
      <p class="muted">{rights}</p>
    {:else}
      <p class="muted">You sign in with {service.name} itself, in your browser. The access is stored on this computer only. {rights}</p>
    {/if}
  {/if}
  {#if error}<p class="error" role="alert">{error}</p>{/if}
</div>

<style>
  form { display: grid; gap: 10px; max-width: 440px; }
  .wide { grid-template-columns: repeat(auto-fit, minmax(190px, 1fr)); max-width: 680px; align-items: end; }
  .wide .row { grid-column: 1 / -1; }
  label { display: grid; gap: 4px; }
  input { width: 100%; min-width: 0; }
  .tick { display: flex; align-items: center; gap: 8px; }
  .tick input { width: auto; }
  .choices { display: flex; flex-wrap: wrap; gap: 8px; }
  .choices [aria-pressed='true'] { border-color: var(--accent); box-shadow: inset 0 0 0 1px var(--accent); font-weight: 600; }
  .note { display: grid; gap: 6px; padding: 10px 14px; background: var(--side); border-radius: 6px; }
  .note h2 { margin: 0; font-size: 13px; }
  ul { list-style: none; margin: 0; padding: 0; display: flex; flex-wrap: wrap; gap: 4px 28px; max-height: 110px; overflow: auto; }
  li { display: flex; flex-wrap: wrap; gap: 0 12px; min-width: 0; }
  .who { min-width: 0; overflow: hidden; text-overflow: ellipsis; }
  @media (max-height: 600px) {
    form { gap: 6px 10px; }
    form input { padding-block: 4px; }
    form, .wide { grid-template-columns: repeat(auto-fit, minmax(130px, 1fr)); max-width: 680px; align-items: end; }
    form p, form .row { grid-column: 1 / -1; }
    .choices { gap: 6px; }
    .note { grid-template-columns: auto minmax(0, 1fr); gap: 4px 14px; padding: 6px 12px; }
    .note h2 { line-height: inherit; }
    .note p { grid-column: 1 / -1; }
    ul { max-height: 48px; }
    /* The question needs the room. */
    .asking { max-height: none; }
    .asking li:not(.asked) { display: none; }
    .choices .button { padding: 3px 9px; }
  }
</style>
