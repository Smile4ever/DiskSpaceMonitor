<script>
  import { pressed } from './keys.js';

  /** A list that only draws the rows you see, so that it can have thousands.
   * A column is { key, title, width, least, rank, start, text(row), sorts }; `first` draws the first one.
   * All columns fit in the width: they shrink to `least`, and then the ones with the highest `rank` go.
   * A row has at least a `key`; `chosen` are the keys of the selected rows. */
  let {
    columns: wanted, rows, first, bar, label,
    sort = $bindable({ by: '', down: true }), chosen = $bindable([]), widths = $bindable({}),
    multiple = true, lines = false, stripes = false, act = () => {}, choose = () => {}, menu, headMenu,
  } = $props();

  const height = 24;
  let box = $state();
  let view = $state(300);
  let wide = $state(600);
  let top = $state(0);
  let at = $state.raw(''); // the key of the row with the focus
  let anchor = '';
  let typed = '';
  let last = 0;

  const id = $props.id();
  const from = $derived(Math.max(0, Math.floor(top / height) - 6));
  const drawn = $derived(rows.slice(from, from + Math.ceil(view / height) + 14));
  const picked = $derived(new Set(chosen));
  const least = (c) => c.least ?? Math.round(c.width * 0.8);
  const fitted = $derived.by(() => {
    const room = wide - 1;
    let list = wanted;
    const need = () => list.reduce((sum, c) => sum + least(c), 0);
    while (list.length > 1 && need() > room) {
      const last = list.slice(1).reduce((a, b) => ((b.rank ?? 0) >= (a.rank ?? 0) ? b : a));
      list = list.filter((c) => c !== last);
    }
    const sizes = list.map((c) => Math.max(least(c), widths[c.key] ?? c.width));
    let over = sizes.reduce((a, b) => a + b, 0) - room;
    // First the columns that nobody gave a width.
    for (const own of [false, true]) {
      const loose = sizes.map((s, i) => ((list[i].key in widths) === own ? s - least(list[i]) : 0));
      const all = loose.reduce((a, b) => a + b, 0);
      const part = over > 0 && all > 0 ? Math.min(1, over / all) : 0;
      loose.forEach((l, i) => (sizes[i] -= l * part));
      over -= all * part;
    }
    // The first one takes what is left.
    sizes[0] -= over;
    return { list, sizes };
  });
  const columns = $derived(fitted.list);
  const sizes = $derived(fitted.sizes.map((s) => `${s}px`).join(' '));
  // How far each level goes in: less when it is deep, so that the names stay in sight.
  const deepest = $derived(rows.reduce((most, r) => Math.max(most, r.depth ?? 0), 1));
  const step = $derived(Math.max(3, Math.min(16, (fitted.sizes[0] - 120) / deepest)));
  const index = (key) => rows.findIndex((r) => r.key === key);

  /** Brings a row in sight. */
  export function show(key) {
    const i = index(key);
    if (i < 0 || !box) return;
    at = anchor = key;
    const y = i * height;
    if (y < box.scrollTop + height || y > box.scrollTop + box.clientHeight - 3 * height) box.scrollTo(0, y - box.clientHeight / 3);
  }

  export const focus = () => box?.focus({ preventScroll: true });

  function pick(i, event) {
    const row = rows[i];
    if (!row) return;
    at = row.key;
    if (multiple && event.shiftKey && index(anchor) >= 0) {
      const [a, b] = [index(anchor), i].sort((x, y) => x - y);
      chosen = rows.slice(a, b + 1).map((r) => r.key);
    } else {
      anchor = row.key;
      if (multiple && (event.ctrlKey || event.metaKey)) chosen = picked.has(row.key) ? chosen.filter((k) => k !== row.key) : [...chosen, row.key];
      else chosen = [row.key];
    }
    choose(row);
  }

  function key(event) {
    const i = index(at);
    const found = pressed(event, i, Math.max(1, Math.floor(view / height) - 2));
    if (!found || !rows.length) return;
    event.preventDefault();
    if (found.to !== undefined) {
      const to = Math.min(rows.length - 1, Math.max(0, found.to));
      pick(to, event);
      const y = to * height;
      if (y < box.scrollTop) box.scrollTop = y;
      else if (y + 2 * height > box.scrollTop + box.clientHeight) box.scrollTop = y + 2 * height - box.clientHeight;
    } else if (found.letter) {
      // Typing goes to the next name that starts like that.
      typed = Date.now() - last < 800 ? typed + found.letter : found.letter;
      last = Date.now();
      const start = typed.toLowerCase();
      const order = [...rows.slice(i + (typed.length > 1 ? 0 : 1)), ...rows.slice(0, i + 1)];
      const row = order.find((r) => (r.name ?? '').toLowerCase().startsWith(start));
      if (row) (pick(index(row.key), {}), show(row.key));
    } else if (found.what === 'all') {
      if (multiple) chosen = rows.map((r) => r.key);
    } else act(found.what, rows[i], event);
  }

  function context(event, row) {
    if (!picked.has(row.key)) {
      chosen = [row.key];
      at = anchor = row.key;
      choose(row);
    }
    menu?.(event, row);
  }

  /** With the menu key: at the row that has the focus. */
  function keyMenu(event) {
    if (event.target !== box) return;
    const i = index(at);
    if (i < 0) return;
    const r = box.getBoundingClientRect();
    const place = { clientX: r.left + 60, clientY: Math.min(r.bottom, r.top + (i + 2) * height - box.scrollTop), preventDefault: () => event.preventDefault() };
    context(place, rows[i]);
  }

  function resize(event, column) {
    event.preventDefault();
    event.stopPropagation();
    const start = event.clientX;
    const width = fitted.sizes[columns.indexOf(column)];
    const way = getComputedStyle(box).direction === 'rtl' ? -1 : 1;
    const move = (e) => (widths = { ...widths, [column.key]: Math.max(least(column), width + way * (e.clientX - start)) });
    const stop = () => (removeEventListener('pointermove', move), removeEventListener('pointerup', stop));
    addEventListener('pointermove', move);
    addEventListener('pointerup', stop);
  }

  /** Makes columns as wide as what is in them. The first one always takes what is left. */
  export function fit(which = columns) {
    const pen = document.createElement('canvas').getContext('2d');
    const { fontFamily } = getComputedStyle(box);
    const now = { ...widths };
    for (const c of which) {
      delete now[c.key];
      if (c.bar || c === columns[0]) continue;
      pen.font = `600 12.5px ${fontFamily}`;
      let most = pen.measureText(`${c.title} ↓`).width;
      pen.font = `13px ${fontFamily}`;
      for (const row of rows.slice(0, 20000)) most = Math.max(most, pen.measureText(c.text(row) ?? '').width);
      // With the space at both sides and the line between columns.
      now[c.key] = Math.max(least(c), Math.min(600, Math.ceil(most) + 20));
    }
    widths = now;
  }

  function order(column) {
    if (column.sorts === false) return;
    sort = { by: column.key, down: sort.by === column.key ? !sort.down : !column.start };
  }
</script>

<!-- svelte-ignore a11y_no_noninteractive_tabindex -->
<div
  class={['table', { lines, stripes }]} role="treegrid" aria-label={label} aria-rowcount={rows.length} aria-multiselectable={multiple} tabindex="0"
  aria-activedescendant={drawn.some((r) => r.key === at) ? `${id}-${index(at)}` : undefined}
  bind:this={box} bind:clientHeight={view} bind:clientWidth={wide} onscroll={() => (top = box.scrollTop)} onkeydown={key} oncontextmenu={keyMenu} style:--columns={sizes} style:--step="{step}px"
>
  <!-- svelte-ignore a11y_interactive_supports_focus -->
  <div class="line heads" role="row" oncontextmenu={(e) => headMenu?.(e)}>
    {#each columns as c (c.key)}
      <div role="columnheader" class={{ end: !c.start }} aria-sort={sort.by === c.key ? (sort.down ? 'descending' : 'ascending') : undefined}>
        <button tabindex="-1" title={c.title} onclick={() => order(c)}>{c.title}{sort.by === c.key ? (sort.down ? ' ↓' : ' ↑') : ''}</button>
        <!-- svelte-ignore a11y_no_static_element_interactions -->
        <span class="grip" onpointerdown={(e) => resize(e, c)} ondblclick={() => fit([c])}></span>
      </div>
    {/each}
  </div>
  <div class="all" style:height="{rows.length * height}px">
    <div class="drawn" style:transform="translateY({from * height}px)">
      {#each drawn as row, i (row.key)}
        <!-- svelte-ignore a11y_click_events_have_key_events, a11y_interactive_supports_focus -->
        <div
          id="{id}-{from + i}" role="row" aria-rowindex={from + i + 1} aria-selected={picked.has(row.key)} aria-level={(row.depth ?? 0) + 1} aria-expanded={row.opens ? !!row.open : undefined}
          class={['line', 'row', { chosen: picked.has(row.key), at: at === row.key, quiet: row.quiet, odd: (from + i) % 2 === 1 }]}
          onclick={(e) => pick(from + i, e)} ondblclick={(e) => act('start', row, e)} oncontextmenu={(e) => context(e, row)}
        >
          {#each columns as c, n (c.key)}
            <div role="gridcell" class={[c.key, { end: !c.start }]} title={!n ? row.name : c.bar ? undefined : c.text(row)}>
              {#if n === 0}{@render first(row)}{:else if c.bar}{@render bar(row)}{:else}{c.text(row)}{/if}
            </div>
          {/each}
        </div>
      {/each}
    </div>
  </div>
</div>

<style>
  .table { overflow: hidden auto; scrollbar-gutter: stable; height: 100%; font-size: 13px; border: 1px solid var(--line); border-radius: 6px; background: var(--bg); user-select: none; position: relative; }
  .table:focus-visible { outline-offset: -1px; }
  .line { display: grid; gap: 0; align-items: stretch; grid-template-columns: var(--columns); height: 24px; width: 100%; }
  .line > div { padding: 0 8px; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; line-height: 24px; }
  .line > .end { text-align: end; font-variant-numeric: tabular-nums; }
  .heads { position: sticky; top: 0; z-index: 1; background: var(--side); border-bottom: 1px solid var(--line); }
  .heads > div { position: relative; border-inline-end: 1px solid var(--line); }
  .heads button { width: 100%; height: 100%; padding: 0; border: 0; background: none; text-align: inherit; overflow: hidden; text-overflow: ellipsis; color: var(--muted); font-size: 12.5px; }
  .heads [aria-sort] button { color: var(--fg); font-weight: 600; }
  .grip { position: absolute; inset-block: 0; inset-inline-end: 0; width: 7px; cursor: col-resize; }
  .row { cursor: default; }
  .stripes .odd { background: var(--side); }
  .lines .row > div { border-inline-end: 1px solid var(--line); border-bottom: 1px solid var(--line); }
  .row:hover { background: var(--hover); }
  .row.chosen { background: color-mix(in srgb, var(--accent) 16%, transparent); }
  .table:focus .row.chosen { background: color-mix(in srgb, var(--accent) 28%, transparent); }
  .table:focus-visible .row.at { outline: 1px dotted var(--fg); outline-offset: -1px; }
  .quiet { color: var(--muted); }
</style>
