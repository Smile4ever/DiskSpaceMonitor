<script>
  import { onMount } from 'svelte';
  import { invoke } from '@tauri-apps/api/core';
  import { listen } from '@tauri-apps/api/event';
  import FileIcon from './FileIcon.svelte';
  import Table from './Table.svelte';
  import { date, number, size } from './format.js';
  import { tm } from './i18n.js';

  /** Deleted files that may still be on the disk. */
  let { disk, call, elevated, confirm, fail, tell } = $props();

  let found = $state.raw(null); // [the rows, how many there are]
  let busy = $state.raw(null);
  let saving = $state(false);
  let text = $state('');
  let sort = $state({ by: 'size', down: true });
  let chosen = $state.raw([]);
  let widths = $state.raw({});

  const chances = { high: 'High', medium: 'Medium', low: 'Low' };
  const order = { low: 0, medium: 1, high: 2 };
  const columns = [
    { key: 'name', title: 'Name', width: 260, least: 120, rank: 0, start: true },
    { key: 'folder', title: 'Folder', width: 320, least: 90, rank: 2, start: true, text: (r) => r.path.slice(0, -1).join(' › ') },
    { key: 'size', title: 'Size', width: 84, rank: 1, text: (r) => size(r.size) },
    { key: 'changed', title: 'Changed', width: 100, rank: 4, text: (r) => date(r.changed) },
    { key: 'chance', title: 'Chance', width: 90, rank: 3, start: true, text: (r) => chances[r.chance] },
  ];
  const get = { name: (r) => r.name, folder: (r) => r.path.slice(0, -1).join('\\'), size: (r) => r.size, changed: (r) => r.changed ?? 0, chance: (r) => order[r.chance] };
  const rows = $derived(
    (found?.[0] ?? [])
      .map((r) => ({ ...r, key: String(r.number), name: r.path.at(-1) }))
      .sort((a, b) => {
        const [x, y] = [get[sort.by](a), get[sort.by](b)];
        return (sort.down ? -1 : 1) * (typeof x === 'string' ? x.localeCompare(y, undefined, { numeric: true }) : x - y);
      })
  );

  const show = async () => (found = await invoke('lost', { text }).catch((e) => (fail(e), null)));
  let timer;
  function type() {
    clearTimeout(timer);
    timer = setTimeout(show, 250);
  }

  async function look() {
    busy = [0, 0, 0];
    chosen = [];
    found = null;
    try {
      await call('find_lost');
      await show();
    } catch (e) {
      if (String(e) !== 'Cancelled.') fail(e);
    }
    busy = null;
  }

  async function save(numbers) {
    saving = true;
    busy = [0, numbers.length, 0];
    try {
      const { done, failed } = await invoke('save_lost', { numbers });
      const names = failed.slice(0, 5).map(([name, why]) => `${name} (${tm(why)})`);
      const text = [done && `Recovered: ${done}. Open the files to see whether they are whole.`, names.length && `Not done: ${names.join(', ')}`].filter(Boolean).join(' ');
      (names.length ? fail : tell)(text);
    } catch (e) {
      fail(e);
    }
    saving = false;
    busy = null;
  }

  async function recover() {
    const numbers = chosen.map(Number);
    const to = await call('save_lost_to').catch(fail);
    if (!Array.isArray(to)) return;
    if (!to[1]) return save(numbers);
    confirm({
      title: 'Save on the same disk?',
      note: 'What you save there can overwrite the deleted files. Another disk is safer.',
      names: [to[0]],
      yes: 'Yes, save here',
      run: () => save(numbers),
    });
  }

  onMount(() => {
    const stop = listen('worked', (e) => busy && (busy = e.payload));
    return () => stop.then((f) => f());
  });
</script>

{#snippet name(r)}<span class="name"><FileIcon place={disk} below={[r.name]} folder={false} /><span title={r.name}>{r.name}</span></span>{/snippet}
{#snippet none()}{/snippet}

<div class="lost">
  {#if !elevated}
    <p>Files that were deleted, also from the recycle bin, are often still on the disk until something else takes their place. Windows only lets an administrator look for them.</p>
    <div><button class="button primary" onclick={() => invoke('elevate').catch(fail)}>Start again as administrator</button></div>
  {:else}
    <div class="ask">
      {#if busy}
        <button class="button" onclick={() => invoke('cancel_work')}>Cancel</button>
        <span class="muted" role="status">{saving ? `Recovering: ${number(busy[0])} of ${number(busy[1])}` : `Deleted files found: ${number(busy[0])}`}</span>
      {:else}
        <button class={['button', { primary: !found }]} onclick={look}>Look for deleted files</button>
        {#if found}
          <input type="search" aria-label="Search" placeholder="Part of the name or folder" bind:value={text} oninput={type} />
          <button class="button primary" disabled={!chosen.length} onclick={recover}>Recover to a folder</button>
          <span class="muted">Found: {number(found[1])}</span>
        {/if}
      {/if}
    </div>
    <p class="muted">Save to another disk when you can: everything new on this one can overwrite what you look for. On an SSD the content is often gone right away.</p>
    {#if found}<div class="list"><Table label="Deleted files" {columns} {rows} first={name} bar={none} bind:sort bind:chosen bind:widths /></div>{/if}
  {/if}
</div>

<style>
  .lost { height: 100%; display: flex; flex-direction: column; gap: 10px; min-height: 0; overflow: auto; }
  .list { flex: 1; min-height: 100px; }
  .ask input { flex: 1; min-width: 120px; }
  .name { display: flex; align-items: center; gap: 5px; height: 24px; }
  .name span { overflow: hidden; text-overflow: ellipsis; }
</style>
