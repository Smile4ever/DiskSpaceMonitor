<script>
  import { onMount } from 'svelte';
  import { invoke } from '@tauri-apps/api/core';
  import Table from './Table.svelte';
  import { moment, number, size } from './format.js';

  /** Older states of the disk that Windows keeps. */
  let { call, elevated, confirm, fail, tell } = $props();

  let found = $state.raw(null); // [the copies: [name, time], the room they take]
  let busy = $state(false);
  let chosen = $state.raw([]);
  let sort = $state({ by: 'made', down: true });
  let widths = $state.raw({});

  const columns = [{ key: 'made', title: 'Made', width: 320, least: 120, rank: 0, start: true }];
  const rows = $derived((found?.[0] ?? []).map(([key, made]) => ({ key, made })).sort((a, b) => (sort.down ? b.made - a.made : a.made - b.made)));

  const load = async () => (found = await call('shadows').catch((e) => (fail(e), null)));

  async function run(name, args, done) {
    busy = true;
    try {
      const count = await call(name, args);
      tell(done(count));
      chosen = [];
    } catch (e) {
      fail(e);
    }
    await load();
    busy = false;
  }

  const make = () => run('make_shadow', {}, () => 'Made a shadow copy.');
  const remove = (ids) =>
    confirm({
      title: `Delete shadow copies: ${number(ids.length)}?`,
      note: 'You can then not go back to these moments any more: restore points and older versions of files from them are gone.',
      names: rows.filter((r) => ids.includes(r.key)).map((r) => moment(r.made)),
      yes: 'Yes, delete',
      run: () => run('remove_shadows', { ids }, (n) => `Deleted: ${number(n)}.`),
    });

  onMount(() => {
    if (elevated) load();
  });
</script>

{#snippet made(r)}<span class="made">{moment(r.made)}</span>{/snippet}
{#snippet none()}{/snippet}

<div class="shadows">
  <p class="muted">Windows keeps older states of a disk for restore points, backups and earlier versions of files. They take room that you do not see among your files.</p>
  {#if !elevated}
    <p>Windows only lets an administrator see and delete them.</p>
    <div><button class="button primary" onclick={() => invoke('elevate').catch(fail)}>Start again as administrator</button></div>
  {:else if found}
    <div class="ask">
      <span>{found[0].length ? `Together they take ${size(found[1])}` : 'There are no shadow copies of this disk.'}</span>
      <span class="grow"></span>
      <button class="button" disabled={busy} onclick={make}>Make one now</button>
      <button class="button" disabled={busy || rows.length < 2} onclick={() => remove(rows.toSorted((a, b) => b.made - a.made).slice(1).map((r) => r.key))}>Delete all but the newest</button>
      <button class="button primary" disabled={busy || !chosen.length} onclick={() => remove(chosen)}>Delete</button>
    </div>
    {#if rows.length}<div class="list"><Table label="Shadow copies" {columns} {rows} first={made} bar={none} bind:sort bind:chosen bind:widths /></div>{/if}
  {/if}
</div>

<style>
  .shadows { height: 100%; display: flex; flex-direction: column; gap: 10px; min-height: 0; overflow: auto; }
  .list { flex: 1; min-height: 100px; }
  .made { display: block; line-height: 24px; overflow: hidden; text-overflow: ellipsis; }
</style>
