<script>
  import { onMount } from 'svelte';
  import { invoke } from '@tauri-apps/api/core';
  import { listen } from '@tauri-apps/api/event';
  import { ask, inFiles, number, size } from './format.js';
  import { ltr, tm } from './i18n.js';
  import { copy, filesItem, line, menu, openFile } from './menu.js';

  let { place, ask: question, busy = $bindable(false) } = $props();

  const groups = [
    ['safe', 'Can go', 'Left over, or made again when needed.'],
    ['ask', 'Your choice', 'Only you know whether you still need this.'],
    ['manual', 'Do this yourself', 'Make this smaller from the program or setting itself.'],
    [null, 'Largest files and folders', 'Folders include what is inside them.'],
  ];

  let stage = $state('start'); // start, scanning, asking, moving, result
  let scanned = $state([0, 0]);
  let items = $state([]);
  let chosen = $state([]);
  let confirming = $state(false);
  let message = $state(null);

  const total = $derived(items.filter((i) => chosen.includes(i.id)).reduce((sum, i) => sum + i.size, 0));
  const working = $derived(['scanning', 'asking', 'moving'].includes(stage));
  $effect(() => {
    busy = working;
  });
  const cloud = $derived(place.kind === 'cloud');
  const canDelete = $derived(!cloud || place.service === 'dropbox' || place.storage);
  const fail = (e) => (message = { text: tm(e), error: true });

  async function analyse(ai) {
    message = null;
    items = [];
    chosen = [];
    scanned = [0, 0];
    stage = 'scanning';
    try {
      items = await invoke('analyse', { disk: ask(place), ai });
      stage = 'result';
    } catch (e) {
      stage = 'start';
      fail(e);
    }
  }

  const show = (i) => invoke('reveal', { id: i.id }).catch(fail);

  async function itemMenu(event, i) {
    const below = i.path.slice(cloud ? 0 : place.id.length).split(/[\\/]/).filter(Boolean);
    const local = cloud ? await filesItem(event, place, below, fail) : [inFiles, () => show(i)];
    menu(event, [
      !i.folder && local && ['Open', () => openFile(place, below, () => show(i)).catch(fail)],
      local,
      cloud && !place.storage && ['Show on the website', () => show(i)],
      ['Copy path', () => copy(i.path).catch(fail)],
      line,
      ['Ask Claude about this', () => question(i.path, [], place)],
    ]);
  }

  async function move() {
    confirming = false;
    message = null;
    stage = 'moving';
    try {
      const { moved, failed } = await invoke('move_to_trash', { ids: $state.snapshot(chosen) });
      const names = failed.map(([id, why]) => `${items.find((i) => i.id === id)?.path} (${tm(why)})`);
      items = items.filter((i) => !moved.includes(i.id));
      chosen = [];
      const done = cloud
        ? place.storage ? `Deleted: ${moved.length}.` : `Deleted from ${place.name}: ${moved.length}. On its website you can still restore this for a while, usually 30 days.`
        : `Moved to the recycle bin: ${moved.length}. Empty it to get the space back.`;
      const not = cloud ? `Not deleted: ${names.join(', ')}` : `Not moved: ${names.join(', ')}`;
      message = { text: [moved.length && done, names.length && not].filter(Boolean).join(' '), error: names.length > 0 };
    } catch (e) {
      fail(e);
    }
    stage = 'result';
  }

  onMount(() => {
    const stops = [
      listen('scanned', (e) => (scanned = e.payload)),
      listen('asking', () => (stage = 'asking')),
    ];
    return () => {
      if (stage === 'scanning' || stage === 'asking') invoke('cancel_analysis');
      stops.forEach((s) => s.then((f) => f()));
    };
  });
</script>

<div class="page">
  <div class="row">
    <div class="grow">
      <h1>Free up space on {cloud ? place.name : ltr(place.id)}</h1>
      {#if place.account}<div class="muted">{place.account}</div>{/if}
    </div>
    {#if place.storage}{:else if cloud}
      <button class="button" onclick={() => invoke('reveal_folder', { disk: ask(place), below: [] }).catch(fail)}>Open website</button>
    {:else}
    <button class="button" onclick={() => invoke('open_storage_settings').catch(fail)}>Open storage settings</button>
    {/if}
  </div>
  {#if message}<p class={{ error: message.error }} role="status">{message.text}</p>{/if}

  {#if stage === 'start'}
    <p>Claude Code can look at your largest files and folders and suggest what can go. You choose; nothing is removed by itself.</p>
    {#if !canDelete}<p>This app may only read in {place.name}, so you remove things there yourself.</p>{/if}
    <p class="muted">
      This sends the names, sizes and dates of up to 350 files and folders to Anthropic, not what is in them. It counts towards your
      Claude usage.
    </p>
    <div class="row">
      <button class="button primary" onclick={() => analyse(true)}>Analyse with Claude</button>
      <button class="button" onclick={() => analyse(false)}>Only list the largest</button>
    </div>
  {:else if working}
    <p role="status">
      {#if stage === 'scanning'}
        {#if cloud}Asking {place.name} for the list of files. The first time can take a minute or more.{:else}Measuring.{/if}
        {#if scanned[0]}Files measured: {number(scanned[0])} ({size(scanned[1] / 1024 ** 3)}){/if}
      {:else if stage === 'asking'}
        Claude is looking at the list. This can take a few minutes.
      {:else}
        {cloud ? `Deleting from ${place.name}.` : 'Moving to the recycle bin.'}
      {/if}
    </p>
    <progress aria-label="Busy"></progress>
    {#if stage !== 'moving'}<div class="row"><button class="button" onclick={() => invoke('cancel_analysis')}>Cancel</button></div>{/if}
  {:else}
    <div class="rest">
    {#each groups.map((g) => [...g, items.filter((i) => i.verdict === g[0])]) as [verdict, name, explanation, list] (name)}
      {#if list.length}
        <section>
          <h2>{name}</h2>
          <p class="muted">{explanation}</p>
          <ul>
            {#each list as i (i.id)}
              <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
              <li oncontextmenu={(e) => itemMenu(e, i)}>
                {#if i.movable}
                  <input type="checkbox" value={i.id} bind:group={chosen} aria-label={i.path} onchange={() => (confirming = false)} />
                {/if}
                <div class="text">
                  {#if i.what}<strong>{i.what}</strong>{/if}
                  <div class="path">{ltr(i.path)}</div>
                  {#if i.advice}<div>{i.advice}</div>{/if}
                  {#if i.synced}<div class="warning">Synced folder: this also disappears from your other devices.</div>{/if}
                  {#if i.shared}<div class="warning">Shared: other people lose this too.</div>{/if}
                </div>
                <div class="side">
                  <strong>{size(i.size)}</strong>
                  {#if !place.storage}<button class="button" onclick={() => show(i)}>Show</button>{/if}
                  <button class="link" onclick={() => question(i.path, [], place)}>Ask Claude</button>
                </div>
              </li>
            {/each}
          </ul>
        </section>
      {/if}
    {/each}
    {#if !items.length}<p>Nothing left to suggest.</p>{/if}
    </div>
  {/if}
{#if stage === 'result'}
  <footer>
    <button class="button" onclick={() => (stage = 'start')}>New analysis</button>
    <span></span>
    {#if confirming}
      <span>{place.storage ? `Delete for good? You cannot get this back. Chosen: ${chosen.length}` : cloud ? `Delete from ${place.name}, on all your devices? Chosen: ${chosen.length}` : `Move to the recycle bin? Chosen: ${chosen.length}`}</span>
      <button class="button" onclick={() => (confirming = false)}>No</button>
      <button class="button primary" onclick={move}>{cloud ? 'Yes, delete' : 'Yes, move'}</button>
    {:else if items.some((i) => i.movable)}
      <button class="button primary" disabled={!chosen.length} onclick={() => (confirming = true)}>
        {[cloud ? `Delete from ${place.name}` : 'Move to recycle bin', chosen.length && `(${size(total)})`].filter(Boolean).join(' ')}
      </button>
    {/if}
  </footer>
{/if}
</div>

<style>
  .rest section + section { margin-top: 18px; }
  footer { display: flex; flex-wrap: wrap; align-items: center; gap: 10px; padding-top: 12px; border-top: 1px solid var(--line); }
  footer span:empty { flex: 1; }
  .warning { color: var(--low); }
  progress { width: 100%; accent-color: var(--accent); }
  ul { list-style: none; margin: 8px 0 0; padding: 0; }
  li { display: flex; gap: 12px; padding: 12px 0; border-top: 1px solid var(--line); }
  li input { margin-top: 3px; flex: none; }
  .text { flex: 1; min-width: 0; }
  li { padding-inline-end: 8px; }
  .path { overflow-wrap: anywhere; font-size: 13px; color: var(--muted); }
  .side { display: grid; justify-items: end; align-content: start; gap: 6px; white-space: nowrap; }
</style>
