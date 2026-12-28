<script>
  import { invoke } from '@tauri-apps/api/core';
  import { example, folders, patterns, windows } from './format.js';
  import { LANGUAGES, tm } from './i18n.js';

  let { status, changed } = $props();
  // svelte-ignore state_referenced_locally
  let form = $state($state.snapshot(status.settings));
  let message = $state(null);
  let installing = $state(false);
  let tab = $state('warnings');
  let inMenu = $state(false);
  if (windows) invoke('in_menu').then((on) => (inMenu = on));

  const tabs = [['warnings', 'Warnings'], ['filter', 'Leave out'], ['commands', 'Commands of your own'], ['general', 'General']];
  const fields = [
    ['Disks in this computer', [
      ['warn', 'Warn below', 'GB', 'A notification, and an orange tray icon.'],
      ['critical', 'Urgent below', 'GB', 'A second warning, and a red tray icon.'],
      ['drop', 'Warn when an hour takes', 'GB', 'Catches a runaway download or log file. 0 turns this off.'],
    ]],
    ['Cloud and network drives', [
      ['cloud', 'Warn below', '%', 'Of the size of each account or drive. The second warning comes at a third of this. USB sticks only change colour.'],
      ['cloud_minutes', 'Check cloud accounts every', 'min', 'More often warns you sooner; less often asks less of the services.'],
    ]],
  ];
  const lists = [
    ['skip_folders', 'Leave out these folders', folders],
    ['only_folders', 'Only look in these folders', folders],
    ['skip_files', 'Leave out these files', patterns],
    ['only_files', 'Only count these files', patterns],
  ];
  const limits = [['smaller', 'Smaller than', 'MB'], ['larger', 'Larger than', 'MB'], ['older', 'Not changed for (days)', ''], ['newer', 'Changed in the last (days)', '']];

  async function save() {
    try {
      const numbers = [...fields.flatMap(([, list]) => list.map(([key]) => form[key])), ...limits.map(([key]) => form.filter[key])];
      if (numbers.some((n) => typeof n !== 'number')) throw 'Fill in a number everywhere.';
      await invoke('save_settings', { settings: $state.snapshot(form) });
      message = { text: 'Saved.' };
      changed();
    } catch (e) {
      message = { text: `Not saved. ${tm(e)}`, error: true };
    }
  }

  const add = () => (form.commands = [...form.commands, { name: '', line: '' }]);
  function drop(i) {
    form.commands = form.commands.filter((_, n) => n !== i);
    save();
  }

  async function chooseLanguage() {
    await save();
    // The texts are fixed once the screens are loaded.
    if (!message.error) location.reload();
  }

  async function update() {
    installing = true;
    try {
      await invoke('install_update');
    } catch (e) {
      message = { text: tm(e), error: true };
    }
    installing = false;
  }

  async function turn(command, event) {
    try {
      const on = await invoke(command, { on: event.target.checked });
      if (command === 'set_in_menu') inMenu = on;
      message = { text: 'Saved.' };
    } catch (e) {
      message = { text: tm(e), error: true };
    }
    changed();
  }
</script>

<div class="page">
  <div class="row">
    <h1 class="grow">Settings</h1>
    <span class={message?.error ? 'error' : 'muted'} role="status">{message?.text ?? 'Changes are saved right away.'}</span>
  </div>
  <div class="tabs" role="tablist">
    {#each tabs as [key, text] (key)}<button role="tab" aria-selected={tab === key} onclick={() => (tab = key)}>{text}</button>{/each}
  </div>
  <div class="rest" role="tabpanel">
    {#if tab === 'warnings'}
      {#each fields as [group, list] (group)}
        <h2>{group}</h2>
        {#each list as [key, name, unit, text] (key)}
          <label class="setting">
            <span class="grow"><span>{name}</span><span class="muted">{text}</span></span>
            <input type="number" min={unit === 'min' ? 5 : 0} max={{ '%': 100, min: 1440 }[unit]} step="any" bind:value={form[key]} onchange={save} />
            <span class="unit">{unit}</span>
          </label>
        {/each}
      {/each}
    {:else if tab === 'filter'}
      <p class="muted">What you leave out does not count anywhere in the lists. One on each line; * stands for any text.</p>
      <div class="two">
        {#each lists as [key, name, hint] (key)}
          <label>{name}<textarea rows="3" dir="ltr" spellcheck="false" placeholder={form.filter.regex ? '' : hint} bind:value={form.filter[key]} onchange={save}></textarea></label>
        {/each}
      </div>
      <div class="checks">
        <label><input type="checkbox" bind:checked={form.filter.regex} onchange={save} />These are regular expressions</label>
      </div>
      <h2>Leave out by size or age (0 is off)</h2>
      <div class="four">
        {#each limits as [key, name, unit] (key)}
          <label>{name}<span class="pair"><input type="number" min="0" step="any" bind:value={form.filter[key]} onchange={save} />{unit}</span></label>
        {/each}
      </div>
    {:else if tab === 'commands'}
      <p class="muted">They appear when you right-click a file or folder. In the command, %p is the full path and %n the name.</p>
      {#each form.commands as c, i (i)}
        <div class="command">
          <input type="text" aria-label="Name" placeholder="Name" bind:value={c.name} onchange={save} />
          <input class="grow" type="text" dir="ltr" aria-label="Command" placeholder={example} bind:value={c.line} onchange={save} />
          <button class="link" onclick={() => drop(i)}>Remove</button>
        </div>
      {/each}
      <div><button class="button" onclick={add}>Add command</button></div>
    {:else}
      <label class="setting">
        <span class="grow">Language</span>
        <select bind:value={form.language} onchange={chooseLanguage}>
          <option value={null}>As on this computer</option>
          {#each LANGUAGES as [code, own] (code)}<option value={code} lang={code}>{own}</option>{/each}
        </select>
      </label>
      <label class="setting">
        <span class="grow"><span>Start at login</span><span class="muted">Only the tray icon appears; the window stays closed.</span></span>
        <input type="checkbox" checked={status.autostart} onchange={(e) => turn('set_autostart', e)} />
      </label>
      {#if windows}
        <label class="setting">
          <span class="grow"><span>In the menu of File Explorer</span><span class="muted">Right-click a folder there to see what takes up space in it.</span></span>
          <input type="checkbox" checked={inMenu} onchange={(e) => turn('set_in_menu', e)} />
        </label>
        <label class="setting">
          <span class="grow"><span>Start as administrator</span><span class="muted">Reads disks faster. Windows asks for permission each time you open the app, not at login.</span></span>
          <input type="checkbox" bind:checked={form.elevate} onchange={save} />
        </label>
      {/if}
      <div class="setting">
        <span class="grow">Version {status.version}</span>
        {#if status.update}
          <button class="button primary" disabled={installing} onclick={update}>{installing ? 'Installing' : `Install version ${status.update}`}</button>
        {/if}
        <button class="link" onclick={() => invoke('open_help', { page: 'changes' }).catch((e) => (message = { text: tm(e), error: true }))}>What is new</button>
      </div>
    {/if}
  </div>
</div>

<style>
  .rest { display: flex; flex-direction: column; gap: 10px; }
  .rest > * { flex: none; }
  .tabs { flex-wrap: wrap; }
  h2 { margin-top: 4px; }
  .setting { display: flex; align-items: center; gap: 10px; padding: 0 2px 8px; border-bottom: 1px solid var(--line); }
  .setting .grow > span { display: block; }
  .setting .muted { font-size: 13px; }
  input[type='number'] { width: 90px; text-align: end; }
  .unit { width: 28px; }
  .two { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 10px 16px; }
  .two label, .four label { display: grid; gap: 4px; align-content: end; }
  .two textarea { width: 100%; resize: none; font-size: 13px; }
  .checks { display: flex; flex-wrap: wrap; gap: 8px 24px; }
  .checks label { display: flex; align-items: center; gap: 8px; }
  .four { display: grid; grid-template-columns: repeat(4, minmax(0, 1fr)); gap: 10px 16px; }
  .pair { display: flex; align-items: center; gap: 6px; }
  .pair input { flex: 1; min-width: 0; }
  .command { display: flex; align-items: center; gap: 10px; }
  .command input { min-width: 0; }
  @media (max-width: 860px) { .four { grid-template-columns: repeat(2, minmax(0, 1fr)); } }
</style>
