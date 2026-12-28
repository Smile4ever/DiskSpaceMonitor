<script>
  import { onMount } from 'svelte';
  import { invoke } from '@tauri-apps/api/core';
  import { listen } from '@tauri-apps/api/event';
  import FileIcon from './FileIcon.svelte';
  import Table from './Table.svelte';
  import { number } from './format.js';
  import { tm } from './i18n.js';

  /** Who may do what in the folder `below`. */
  let { disk, call, below, fullPath, menu, fail, tell } = $props();

  let found = $state.raw(null);
  let busy = $state.raw(null);
  let files = $state(false);
  let level = $state('any');
  let account = $state('');
  let without = $state('');
  let sort = $state({ by: 'name', down: false });
  let chosen = $state.raw([]);
  let widths = $state.raw({});

  const FULL = 0x1f01ff, MODIFY = 0x1301bf, RUN = 0x1200a9, READ = 0x120089, WRITE = 0x116;
  /** Windows also has four words for a whole set. */
  function plain(mask) {
    const has = (bit) => Math.floor(mask / bit) % 2 === 1;
    let bits = mask % 0x1000_0000;
    if (has(0x1000_0000)) bits |= FULL;
    if (has(0x2000_0000)) bits |= 0x1200a0;
    if (has(0x4000_0000)) bits |= 0x120116;
    if (has(0x8000_0000)) bits |= READ;
    return bits;
  }
  const all = (bits, wanted) => (bits & wanted) === wanted;
  function naming(mask) {
    const bits = plain(mask);
    if (all(bits, FULL)) return 'Full control';
    if (all(bits, MODIFY)) return 'Change';
    const write = all(bits, WRITE);
    if (all(bits, RUN)) return write ? 'Read, run and write' : 'Read and run';
    if (all(bits, READ)) return write ? 'Read and write' : 'Read';
    return write ? 'Write' : 'Special';
  }
  // Anything with which something can disappear or become different.
  const levels = { any: () => true, change: (bits) => (bits & 0xd0156) !== 0, full: (bits) => all(bits, FULL) };
  function scope(r) {
    if (!r.folder) return 'This file';
    if (r.here && r.folders && r.files) return 'This folder and everything in it';
    if (r.here && !r.folders && !r.files) return 'Only this folder';
    if (!r.here && r.folders && r.files) return 'Only what is in it';
    if (r.folders) return r.here ? 'This folder and the folders in it' : 'The folders in it';
    return r.here ? 'This folder and the files in it' : 'The files in it';
  }

  const pattern = $derived.by(() => {
    try {
      return without.trim() ? new RegExp(without, 'i') : null;
    } catch {
      return null;
    }
  });
  const cells = {
    name: (r) => r.name,
    account: (r) => r.account,
    access: (r) => (r.allows ? 'Allowed' : 'Forbidden'),
    rights: (r) => naming(r.mask),
    inherited: (r) => (r.inherited ? 'Yes' : 'No'),
    scope,
    mask: (r) => `0x${r.mask.toString(16).toUpperCase().padStart(8, '0')}`,
  };
  const rows = $derived.by(() => {
    const text = account.trim().toLowerCase();
    const list = (found?.rows ?? [])
      .filter((r) => levels[level](plain(r.mask)) && r.account.toLowerCase().includes(text) && !pattern?.test(r.account))
      .map((r, i) => ({ ...r, key: String(i), path: r.below, item: { folder: r.folder }, name: r.below.slice(below.length).join(' › ') || (r.below.at(-1) ?? disk.id) }));
    const get = cells[sort.by] ?? cells.name;
    return list.sort((a, b) => (sort.down ? -1 : 1) * get(a).localeCompare(get(b), undefined, { numeric: true }));
  });
  const columns = [
    { key: 'name', title: 'Name', width: 260, least: 110, rank: 0, start: true },
    { key: 'account', title: 'Account', width: 220, least: 100, rank: 1, start: true, text: cells.account },
    { key: 'rights', title: 'Rights', width: 130, least: 80, rank: 2, start: true, text: cells.rights },
    { key: 'access', title: 'Access', width: 84, least: 70, rank: 3, start: true, text: cells.access },
    { key: 'scope', title: 'Counts for', width: 210, least: 90, rank: 4, start: true, text: scope },
    { key: 'inherited', title: 'Inherited', width: 76, least: 60, rank: 5, start: true, text: cells.inherited },
    { key: 'mask', title: 'Code', width: 92, rank: 6, start: true, text: cells.mask },
  ];

  async function look() {
    busy = [0, 0];
    try {
      found = await call('permissions', { below, files });
    } catch (e) {
      if (String(e) !== 'Cancelled.') fail(e);
    }
    busy = null;
  }

  async function save() {
    const table = [columns.map((c) => c.title), ...rows.map((r) => columns.map((c) => (c.key === 'name' ? fullPath(r.below) : c.text(r))))];
    if (await invoke('save_table', { name: 'permissions.csv', rows: table }).catch(fail)) tell('Saved.');
  }

  onMount(() => {
    look();
    const stop = listen('worked', (e) => busy && (busy = e.payload));
    return () => stop.then((f) => f());
  });
</script>

{#snippet name(r)}<span class="name"><FileIcon place={disk} below={r.below} folder={r.folder} /><span title={r.name}>{r.name}</span></span>{/snippet}
{#snippet none()}{/snippet}

<div class="rights">
  <div class="ask">
    <span class="where" title={fullPath(below)}>{fullPath(below)}</span>
    <label><input type="checkbox" bind:checked={files} disabled={!!busy} />Files too</label>
    {#if busy}
      <button class="button" onclick={() => invoke('cancel_work')}>Cancel</button>
      <span class="muted" role="status">Looked at: {number(busy[0])} of {number(busy[1])}</span>
    {:else}
      <button class="button" onclick={look}>Look again</button>
      <button class="button" disabled={!rows.length} onclick={save}>Save list</button>
    {/if}
  </div>
  <div class="ask">
    <select aria-label="Rights" bind:value={level}>
      <option value="any">All rights</option><option value="change">May change something</option><option value="full">Full control</option>
    </select>
    <input type="search" aria-label="Part of the account" placeholder="Part of the account" bind:value={account} />
    <input type="search" aria-label="Leave out accounts" placeholder="Leave out accounts" bind:value={without} />
    {#if found}<span class="muted">Found: {number(rows.length)}</span>{/if}
    {#if found?.closed}<span class="muted">Not readable: {number(found.closed)}</span>{/if}
  </div>
  <p class="muted">Of what is in this folder you only see where it differs from the folder above it.</p>
  <div class="list"><Table label="Permissions" {columns} {rows} first={name} bar={none} bind:sort bind:chosen bind:widths {menu} /></div>
</div>

<style>
  .rights { height: 100%; display: flex; flex-direction: column; gap: 8px; min-height: 0; }
  .list { flex: 1; min-height: 0; }
  .where { max-width: 45%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-weight: 600; }
  .ask input[type='search'] { flex: 1; min-width: 120px; }
  .name { display: flex; align-items: center; gap: 5px; height: 24px; }
  .name span { overflow: hidden; text-overflow: ellipsis; }
</style>
