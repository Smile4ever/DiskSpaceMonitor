<script>
  import { LOCALE } from './i18n.js';

  let { points, edge, days, end, limits, title } = $props();

  const left = 58, right = 8, top = 12, bottom = 24;
  const hour = 3600_000;
  let width = $state(0);
  let height = $state(0);
  let hover = $state(null);

  const start = $derived(end - days * 24 * hour);
  const drawn = $derived(edge === null ? points : [{ time: start, free: edge }, ...points]);
  const scale = $derived.by(() => {
    const values = drawn.map((p) => p.free);
    const min = Math.min(...values);
    const max = Math.max(...values);
    // Small accounts need a finer scale than a disk.
    const raw = Math.max(max - min, Math.min(8, max / 5), 0.1) / 3;
    const magnitude = 10 ** Math.floor(Math.log10(raw));
    const step = [1, 2, 5, 10].find((n) => raw <= n * magnitude) * magnitude;
    const low = Math.max(0, Math.floor(min / step - 0.3) * step);
    const high = Math.ceil(max / step + 0.3) * step;
    const ticks = Array.from({ length: Math.round((high - low) / step) + 1 }, (_, i) => low + i * step);
    return { low, high, ticks, digits: Math.max(0, -Math.floor(Math.log10(step) + 1e-9)) };
  });
  const x = (t) => left + ((t - start) / (end - start)) * (width - left - right);
  const y = (v) => top + ((scale.high - v) / (scale.high - scale.low)) * (height - top - bottom);

  // One line through all points, also over the time that the computer was off.
  const line = $derived(drawn.map((p, i) => `${i ? 'L' : 'M'}${x(p.time).toFixed(1)} ${y(p.free).toFixed(1)}`).join(''));
  const area = $derived(`${line}L${x(end).toFixed(1)} ${height - bottom}L${x(drawn[0].time).toFixed(1)} ${height - bottom}Z`);
  const last = $derived(points.at(-1));
  const times = $derived([0, 1, 2, 3, 4].map((i) => start + ((end - start) * i) / 4));
  const marks = $derived(
    [['Warning', limits[0], 'low'], ['Urgent', limits[1], 'critical']].filter(([, v]) => v > scale.low && v < scale.high)
  );
  const gb = (v, digits) => v.toLocaleString(LOCALE, { minimumFractionDigits: digits, maximumFractionDigits: digits });
  const format = (t, options) => new Intl.DateTimeFormat(LOCALE, options).format(t);
  const axis = (t) => format(t, days === 1 ? { hour: '2-digit', minute: '2-digit' } : { day: 'numeric', month: 'short' });

  function move(event) {
    const at = event.clientX - event.currentTarget.getBoundingClientRect().left;
    hover = points.reduce((a, b) => (Math.abs(x(b.time) - at) < Math.abs(x(a.time) - at) ? b : a));
  }
</script>

<div class="plot" bind:clientWidth={width} bind:clientHeight={height}>
  {#if width > 100 && height > 60}
    <svg {width} {height} role="img" aria-label="{title}: {gb(last.free, 1)} GB" onpointermove={move} onpointerleave={() => (hover = null)}>
      {#each scale.ticks as v (v)}
        <line class="grid" x1={left} x2={width - right} y1={y(v)} y2={y(v)} />
        <text x={left - 8} y={y(v) + 4} text-anchor="end">{gb(v, scale.digits)} GB</text>
      {/each}
      {#each times as t, i (i)}
        <text x={x(t)} y={height - 5} text-anchor={i === 0 ? 'start' : i === 4 ? 'end' : 'middle'}>{axis(t)}</text>
      {/each}
      <path class="area" d={area} />
      <path class="line" d={line} />
      {#each marks as [name, v, kind] (name)}
        <line class="mark" style:stroke="var(--{kind})" x1={left} x2={width - right} y1={y(v)} y2={y(v)} />
        <text class="name" x={left + 4} y={y(v) - 5}>{name}</text>
      {/each}
      {#if hover}<line class="cursor" x1={x(hover.time)} x2={x(hover.time)} y1={top} y2={height - bottom} />{/if}
      <circle cx={x((hover ?? last).time)} cy={y((hover ?? last).free)} r="4.5" />
    </svg>
    {#if hover}
      <div class="tip" style:left="{Math.min(Math.max(x(hover.time), left + 60), width - 70)}px">
        <strong>{gb(hover.free, Math.max(1, scale.digits))} GB</strong>
        {format(hover.time, { day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' })}
      </div>
    {/if}
  {/if}
</div>

<style>
  .plot { direction: ltr; position: relative; overflow: hidden; flex: 1; min-height: 0; }
  svg { display: block; }
  text { fill: var(--muted); font-size: 12px; font-variant-numeric: tabular-nums; }
  .grid { stroke: var(--line); opacity: 0.7; }
  .mark { stroke-width: 1.5; stroke-dasharray: 6 4; }
  .name { fill: var(--fg); }
  .cursor { stroke: var(--muted); }
  .line { fill: none; stroke: var(--accent); stroke-width: 2; stroke-linejoin: round; stroke-linecap: round; }
  .area { fill: var(--accent); opacity: 0.1; }
  circle { fill: var(--accent); stroke: var(--bg); stroke-width: 2; }
  .tip { position: absolute; top: 0; transform: translateX(-50%); display: grid; padding: 5px 10px; font-size: 12.5px; background: var(--raised); border: 1px solid var(--line); border-radius: 6px; white-space: nowrap; pointer-events: none; }
</style>
