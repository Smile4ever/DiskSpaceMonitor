<script>
  /** The trend in miniature: only the shape of the line and where it is now. `least` keeps a small change small. */
  let { points, least, state } = $props();

  const width = 120, height = 26, room = 4;
  const line = $derived.by(() => {
    const [start, end] = [points[0].time, points.at(-1).time];
    const values = points.map((p) => p.free);
    const [min, max] = [Math.min(...values), Math.max(...values)];
    const range = Math.max(max - min, least);
    const top = (max + min + range) / 2;
    const x = (t) => room + ((t - start) / Math.max(1, end - start)) * (width - 2 * room);
    const y = (v) => room + ((top - v) / range) * (height - 2 * room);
    return { path: points.map((p, i) => `${i ? 'L' : 'M'}${x(p.time).toFixed(1)} ${y(p.free).toFixed(1)}`).join(''), y: y(values.at(-1)) };
  });
</script>

<svg {width} {height} aria-hidden="true" class={state}>
  <path class="area" d="{line.path}L{width - room} {height}L{room} {height}Z" />
  <path class="line" d={line.path} />
  <circle cx={width - room} cy={line.y} r="3" />
</svg>

<style>
  svg { display: block; flex: none; color: var(--accent); }
  .low { color: var(--low); }
  .critical { color: var(--critical); }
  .line { fill: none; stroke: currentColor; stroke-width: 2; stroke-linejoin: round; stroke-linecap: round; }
  .area { fill: currentColor; opacity: 0.12; }
  circle { fill: currentColor; stroke: var(--bg); stroke-width: 1; }
</style>
