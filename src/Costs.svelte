<script>
  import { untrack } from 'svelte';
  import { number, size } from './format.js';

  /** What it would cost to keep this somewhere, with cheaper places for what nobody changes any more. */
  let { call, below, version, fail } = $props();

  const names = ['Often used', 'Now and then', 'Rarely', 'Archive'];
  const usual = { days: [30, 90, 180], prices: [0.0184, 0.01, 0.0036, 0.002] };
  const load = () => {
    try {
      return { ...usual, ...JSON.parse(localStorage.getItem('costs')) };
    } catch {
      return usual;
    }
  };
  let form = $state(load());
  let found = $state.raw(null);
  let turn = 0;

  $effect(() => {
    version;
    const days = form.days.map((d) => Number(d) || 0);
    localStorage.setItem('costs', JSON.stringify(form));
    const mine = ++turn;
    const path = [...below];
    untrack(() => call('ages', { below: path, days }).then((f) => mine === turn && (found = f), fail));
  });

  const money = (n) => number(n, n < 100 ? 2 : 0);
  const rows = $derived.by(() => {
    if (!found) return [];
    const all = found.reduce((sum, [gb]) => sum + gb, 0) || 1;
    const files = found.reduce((sum, [, n]) => sum + n, 0) || 1;
    return found.map(([gb, n], i) => ({ name: names[i], gb, n, part: gb / all, share: n / files, cost: gb * (Number(form.prices[i]) || 0) }));
  });
  const now = $derived(rows.reduce((sum, r) => sum + r.gb, 0) * (Number(form.prices[0]) || 0));
  const best = $derived(rows.reduce((sum, r) => sum + r.cost, 0));
</script>

<div class="costs">
  <p class="muted">What this would cost with a storage service, by how long ago files were changed. Fill in the prices of your own service.</p>
  <div class="sums">
    <div><span class="muted">Everything often used</span><strong>{money(now)}</strong></div>
    <div><span class="muted">Divided by age</span><strong>{money(best)}</strong></div>
    <div><span class="muted">Difference</span><strong>{money(now - best)}</strong></div>
  </div>
  <div class="grid" role="table" aria-label="Storage costs">
    <div class="line head" role="row">
      <span role="columnheader">Kind of storage</span><span role="columnheader">Older than (days)</span><span role="columnheader">Price per GB per month</span>
      <span role="columnheader">Size</span><span role="columnheader">Files</span><span role="columnheader" class="end">Costs</span>
    </div>
    {#each rows as r, i (i)}
      <div class="line" role="row">
        <span role="cell" class="tier"><i style:--part="{100 - 24 * i}%"></i>{r.name}</span>
        <span role="cell">{#if i}<input type="number" min="0" step="1" aria-label="Older than (days)" bind:value={form.days[i - 1]} />{/if}</span>
        <span role="cell"><input type="number" min="0" step="any" aria-label="Price per GB per month" bind:value={form.prices[i]} /></span>
        <span role="cell" class="bar"><b>{size(r.gb)}</b><span class="track"><span style:--part="{100 - 24 * i}%" style:width="{100 * r.part}%"></span></span></span>
        <span role="cell" class="bar"><b>{number(r.n)}</b><span class="track"><span style:--part="{100 - 24 * i}%" style:width="{100 * r.share}%"></span></span></span>
        <span role="cell" class="end">{money(r.cost)}</span>
      </div>
    {/each}
  </div>
  <div><button class="button" onclick={() => (form = structuredClone(usual))}>Usual prices</button></div>
</div>

<style>
  .costs { container-type: inline-size; height: 100%; overflow: auto; display: flex; flex-direction: column; gap: 14px; }
  .sums { display: flex; flex-wrap: wrap; gap: 8px 36px; }
  .sums div { display: grid; }
  .sums strong { font-size: 20px; font-variant-numeric: tabular-nums; }
  .line { display: grid; grid-template-columns: minmax(90px, 1fr) 96px 110px minmax(90px, 1.4fr) minmax(80px, 1.2fr) 80px; gap: 12px; align-items: center; padding: 7px 0; border-bottom: 1px solid var(--line); }
  .head { color: var(--muted); font-size: 12.5px; align-items: end; }
  input { width: 100%; padding: 4px 8px !important; text-align: end; }
  .tier { display: flex; align-items: center; gap: 8px; font-weight: 600; }
  .tier i { flex: none; width: 12px; height: 12px; border-radius: 2px; }
  i, .track span { background: color-mix(in oklab, var(--accent) var(--part), var(--track)); }
  .bar { display: grid; gap: 4px; font-variant-numeric: tabular-nums; }
  .bar b { font-weight: 400; }
  .track { display: block; height: 8px; border-radius: 4px; background: none; }
  .track span { display: block; height: 100%; min-width: 2px; border-radius: 0 4px 4px 0; }
  .end { text-align: end; font-variant-numeric: tabular-nums; }
  @container (max-width: 620px) {
    .line { grid-template-columns: minmax(70px, 1fr) 72px 82px 70px 60px 58px; gap: 8px; }
    .bar .track { display: none; }
  }
</style>
