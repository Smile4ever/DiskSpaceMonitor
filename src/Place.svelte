<script>
  import { invoke } from '@tauri-apps/api/core';
  import Chart from './Chart.svelte';
  import Explorer from './Explorer.svelte';
  import Icon from './Icon.svelte';
  import Spark from './Spark.svelte';
  import { date, forecast, level, levels, limits, moment, percent, size } from './format.js';
  import { tm } from './i18n.js';

  let { place, check, checking = false, settings, clean, ask, full = $bindable(false), target, picked, opened } = $props();
  // Nothing to follow where there is no limit, or of what comes and goes.
  const follows = $derived(!!place.total && !['removable', 'device'].includes(place.kind));
  const lists = $derived(place.kind !== 'cloud' || place.lists || place.local);

  const day = 24 * 3600_000;
  const ranges = [['Day', 1], ['Week', 7], ['Month', 30]];
  let days = $state(1);
  let saved = $state([]);
  let end = $state(Date.now());
  let error = $state('');

  const points = $derived([...saved, { time: end, free: place.free }]);
  const start = $derived(end - days * day);
  const first = $derived(points.findIndex((p) => p.time >= start));
  const shown = $derived(points.slice(first));
  // Where the line enters the chart, on its way from the last point before it.
  const edge = $derived.by(() => {
    if (first < 1) return null;
    const [a, b] = [points[first - 1], points[first]];
    return a.free + ((b.free - a.free) * (start - a.time)) / (b.time - a.time);
  });
  const difference = $derived(place.free - (edge ?? shown[0].free));
  const words = (gb) => (Math.abs(gb) < 0.05 ? 'No change' : gb < 0 ? `Less free: ${size(-gb)}` : `More free: ${size(gb)}`);
  const change = $derived(words(difference));
  const state = $derived(level(place, settings));
  const outlook = $derived(forecast(points, place.free));
  // The past month in miniature, or as much of it as is known.
  const month = $derived(points.filter((p) => p.time >= end - 30 * day));
  const moved = $derived(place.free - month[0].free);
  const story = $derived([`${date(month[0].time / 1000)} – ${date(end / 1000)}`, words(moved), outlook].filter(Boolean).join('. '));
  let explorer = $state();

  async function load() {
    try {
      const rows = await invoke('history', { disk: place.id, days: 60 });
      saved = rows.map((r) => ({ time: new Date(r.time).getTime(), free: r.free }));
      end = Date.now();
    } catch (e) {
      error = tm(e);
    }
  }

  // Again after every check.
  $effect(() => {
    place.free;
    load();
  });

  /** The page of the service itself, for an account of which the app cannot see the files. */
  const website = () => invoke('reveal_folder', { disk: place.key, below: [] }).catch((e) => (error = tm(e)));

</script>

{#snippet trend()}
  <div class="trend">
    {#if !lists && place.service === 'drive'}<p class="muted">To see the files here too, disconnect this account and connect it again, with the files ticked.</p>{/if}
    <div class="row">
      <span class="grow muted">{shown.length > 2 ? [change, outlook].filter(Boolean).join('. ') : ''}</span>
      <div class="ranges">
        {#each ranges as [name, value] (value)}
          <button aria-pressed={days === value} onclick={() => (days = value)}>{name}</button>
        {/each}
      </div>
    </div>
    {#if shown.length > 2}
      <Chart points={shown} {edge} {days} {end} limits={limits(place, settings)} title="Free space on {place.name}" />
    {:else}
      <p class="muted">The line appears here once there are a few measurements.</p>
    {/if}
  </div>
{/snippet}

<div class="place">
  {#if !(full && lists)}
    <header>
      <div class="row">
        <h1 title={place.name}>{place.name}</h1>
        {#if place.account}<span class="muted account" title={place.account}>{place.account}</span>{/if}
        <span class="grow"></span>
        {#if place.total}<span class={['state', state]} title={levels[state].text}><Icon name={levels[state].icon} /><span class="word">{levels[state].text}</span></span>{/if}
        {#if place.kind === 'fixed' || place.kind === 'cloud'}
          {#if place.kind === 'fixed' || place.lists}
            <button class="button primary" onclick={clean}>Free up space</button>
          {:else}
            <button class="button primary" onclick={website}>See the largest files</button>
          {/if}
        {/if}
      </div>
      {#if place.total}
      <div class="row used-row">
        <span><strong>{size(place.free)}</strong> free of {size(place.total)}</span>
        <div class="bar" role="img" aria-label="{percent((place.total - place.free) / place.total)}% used">
          <span class={['used', state]} style:width="{(100 * (place.total - place.free)) / place.total}%"></span>
          {#if limits(place, settings)[0] < place.total}
            <span class="limit" style:inset-inline-start="{100 * (1 - limits(place, settings)[0] / place.total)}%"></span>
          {/if}
        </div>
        {#if follows && lists && month.length > 2}
          <button class="mini" title={story} aria-label={['Trend', story].join('. ')} onclick={() => explorer.showTrend()}>
            <Spark points={month} least={place.total / 50} {state} />
            <span class="moved">{Math.abs(moved) < 0.05 ? '' : `${moved < 0 ? '−' : '+'}${size(Math.abs(moved))}`}</span>
          </button>
        {/if}
        <span class="muted warns">{!follows ? 'No notifications for what you plug in' : `Warns below ${size(limits(place, settings)[0])}`}</span>
      </div>
      {:else}<p class="muted">This storage has no limit, so there are no warnings.</p>{/if}
      {#if place.error}
        <div class="row failed" role="status">
          <Icon name="alert" />
          <span class="why" title={tm(place.error)}>Check failed: {tm(place.error)}</span>
          {#if saved.length}<span class="muted">Last checked: {moment(saved.at(-1).time / 1000)}</span>{/if}
          <button class="link" disabled={checking} onclick={check}>{checking ? 'Checking' : 'Check now'}</button>
        </div>
      {/if}
      {#if error}<p class="error" role="alert">{error}</p>{/if}
    </header>
  {/if}
  <div class="files">
    {#if lists}
      <Explorer bind:this={explorer} disk={place} {ask} commands={settings.commands} filter={settings.filter} trend={follows ? trend : null} bind:full {target} {picked} {opened} />
    {:else}
      {@render trend()}
    {/if}
  </div>
</div>

<style>
  .place { container-type: inline-size; height: 100%; min-height: 0; display: flex; flex-direction: column; gap: 10px; padding: 14px 18px; }
  header { flex: none; display: grid; grid-template-columns: minmax(0, 1fr); gap: 8px; }
  header .row { flex-wrap: nowrap; white-space: nowrap; }
  header .row > .grow { flex-basis: 0; }
  .used-row .muted { overflow: hidden; text-overflow: ellipsis; }
  /* Little room: the name goes first, the sign and the bar say the rest. */
  @container (max-width: 560px) {
    .state.ok .word, .warns, .moved { display: none; }
  }
  h1 { flex: 0 1 auto; }
  h1 { font-size: 18px; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .account { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .used-row strong { font-size: 18px; letter-spacing: -0.01em; }
  .failed :global(svg) { flex: none; color: var(--low); }
  .why { min-width: 0; overflow: hidden; text-overflow: ellipsis; }
  .files { flex: 1; min-height: 0; }
  .trend { height: 100%; min-height: 0; display: flex; flex-direction: column; gap: 10px; }
  .trend > .row { flex: none; }
  .state { display: inline-flex; align-items: center; gap: 6px; }
  .state.ok :global(svg) { color: var(--ok); }
  .state.low :global(svg) { color: var(--low); }
  .state.critical :global(svg) { color: var(--critical); }
  .bar { flex: 1; min-width: 80px; position: relative; height: 10px; border-radius: 4px; background: var(--track); }
  .used { display: block; height: 100%; border-radius: 4px; background: var(--accent); }
  .used.low { background: var(--low); }
  .used.critical { background: var(--critical); }
  .mini { flex: none; display: flex; align-items: center; gap: 6px; padding: 0 6px; border: 0; border-radius: 6px; background: none; color: var(--muted); font-variant-numeric: tabular-nums; }
  .mini:hover { background: var(--hover); }
  .limit { position: absolute; top: -3px; bottom: -3px; width: 2px; background: var(--fg); }
  .ranges { display: flex; border: 1px solid var(--line); border-radius: 6px; overflow: hidden; }
  .ranges button { background: none; border: 0; padding: 4px 12px; }
  .ranges button:focus-visible { outline-offset: -2px; }
  .ranges button:hover { background: var(--hover); }
  .ranges [aria-pressed='true'] { background: var(--track); font-weight: 600; }
</style>
