<script>
  import { invoke } from '@tauri-apps/api/core';
  import { ask, number, size } from './format.js';

  /** Everything in the folder `below` as a surface as large as its size. `chosen` are paths from the root of the disk. */
  let { disk, below, options, mark = '#ffffff', highlight, chosen, version, unknown, choose, zoom, menu, fail } = $props();

  let canvas = $state();
  let width = $state(0);
  let height = $state(0);
  let drawn = $state.raw(null); // { number, scale, levels, w, h }
  let hover = $state.raw(null);
  let marks = $state.raw([]);
  // Not reactive: drawing must not lead to drawing again.
  let latest = 0;
  let asking = false;
  let next = null;

  // Next to the pointer, and always whole inside the window.
  let tipWide = $state(0);
  let tipHigh = $state(0);
  const tip = $derived.by(() => {
    if (!hover) return null;
    const { x, y } = hover.at;
    const over = y + 20 + tipHigh > innerHeight - 8;
    return { x: Math.max(8, Math.min(x - tipWide / 2, innerWidth - tipWide - 10)), y: Math.max(8, over ? y - tipHigh - 12 : y + 20) };
  });

  const round = $derived(options.view === 'sunburst');
  const names = $derived({ free: 'Free space', unknown });

  async function draw(args) {
    const turn = ++latest;
    try {
      const answer = await invoke('draw', { ...args, number: turn });
      if (turn !== latest || !canvas) return;
      const { width: w, height: h, scale } = args.options;
      const long = new DataView(answer).getUint32(0, true);
      const [labels, levels] = JSON.parse(new TextDecoder().decode(new Uint8Array(answer, 4, long)));
      canvas.width = w;
      canvas.height = h;
      const pen = canvas.getContext('2d');
      pen.putImageData(new ImageData(new Uint8ClampedArray(answer.slice(4 + long)), w, h), 0, 0);
      pen.font = getComputedStyle(canvas).font.replace(/[\d.]+px/, 12 * scale + 'px');
      pen.textBaseline = 'middle';
      for (const { text, area, colour } of labels) {
        pen.save();
        pen.beginPath();
        pen.rect(area.x, area.y, area.w - 4 * scale, area.h);
        pen.clip();
        const light = colour === 'frame' || [1, 3, 5].reduce((sum, i, n) => sum + parseInt(colour.slice(i, i + 2), 16) * [0.3, 0.59, 0.11][n], 0) < 140;
        pen.fillStyle = light ? '#fff' : '#000';
        pen.fillText(text, area.x + 5 * scale, area.y + area.h / 2);
        pen.restore();
      }
      hover = null;
      drawn = { number: turn, scale, levels, w: w / scale, h: h / scale };
    } catch (e) {
      if (turn === latest) fail(e);
    }
  }

  let timer;
  $effect(() => {
    version;
    if (width < 20 || height < 20) return;
    const scale = devicePixelRatio;
    const args = {
      disk: ask(disk),
      below: [...below],
      options: { ...options, width: Math.round(width * scale), height: Math.round(height * scale), scale, highlight },
    };
    clearTimeout(timer);
    // Not for every step of a window that gets another size.
    timer = setTimeout(() => draw(args), latest ? 60 : 0);
  });

  /** The selected things on the map, for as far as they are in the folder that it shows. */
  $effect(() => {
    if (!drawn) return;
    const inside = chosen.filter((p) => p.length > below.length && below.every((name, i) => p[i] === name)).slice(0, 200);
    const now = drawn.number;
    if (!inside.length) marks = [];
    else invoke('locate', { number: now, paths: inside.map((p) => p.slice(below.length)) }).then((found) => now === drawn?.number && (marks = found));
  });

  /** The outline of something, in pixels of the window. A thick line needs `room` to stay whole at the edge of the map. */
  function outline({ area: { x, y, w, h }, outline: known }, room = 0.5) {
    if (known) return known;
    const { scale: s, levels } = drawn;
    if (!round) {
      const flame = options.view === 'flame';
      const [left, top, wide, high] = flame ? [x * drawn.w, (y * drawn.h) / levels, w * drawn.w, drawn.h / levels] : [x / s, y / s, w / s, h / s];
      const within = (from, long, most) => {
        const start = Math.min(Math.max(room, from + 0.5), most - room - 1);
        return [start, Math.max(1, Math.min(from + long - 0.5, most - room) - start)];
      };
      const [[l, long], [t, tall]] = [within(left, wide, drawn.w), within(top, high, drawn.h)];
      return `M${l} ${t}h${long}v${tall}h${-long}z`;
    }
    const ring = Math.min(drawn.w, drawn.h) / 2 / levels;
    const point = (turn, r) => `${drawn.w / 2 + Math.sin(turn * 2 * Math.PI) * r} ${drawn.h / 2 - Math.cos(turn * 2 * Math.PI) * r}`;
    const [a, b, near, far] = [x, x + Math.min(w, 0.9999), y * ring, (y + 1) * ring];
    const large = w > 0.5 ? 1 : 0;
    return `M${point(a, far)}A${far} ${far} 0 ${large} 1 ${point(b, far)}L${point(b, near)}A${near} ${near} 0 ${large} 0 ${point(a, near)}z`;
  }

  const spot = (x, y) => invoke('point', { number: drawn.number, x: x * drawn.scale, y: y * drawn.scale }).catch(() => null);

  /** One question at a time; of what happens meanwhile only the last one counts. */
  async function move(event) {
    if (!drawn) return;
    next = [event.offsetX, event.offsetY, { x: event.clientX, y: event.clientY }];
    if (asking) return;
    asking = true;
    while (next) {
      const [x, y, at] = next;
      next = null;
      const found = await spot(x, y);
      hover = found && { ...found, at };
    }
    asking = false;
  }

  function leave() {
    next = null;
    hover = null;
  }

  const whole = (s) => [...below, ...s.path];

  async function click(event) {
    const s = drawn && (await spot(event.offsetX, event.offsetY));
    if (s && !s.extra) choose(whole(s), s.item.folder);
    else if (!s && round && below.length) zoom(below.slice(0, -1));
  }

  /** One folder further, towards the pointer. */
  async function enter(event) {
    const s = drawn && (await spot(event.offsetX, event.offsetY));
    if (s && !s.extra && (s.path.length > 1 || s.item.folder)) zoom([...below, s.path[0]]);
  }

  async function context(event) {
    event.preventDefault();
    const { clientX, clientY } = event;
    const s = drawn && (await spot(event.offsetX, event.offsetY));
    if (!s || s.extra) return;
    choose(whole(s), s.item.folder);
    menu({ clientX, clientY, preventDefault() {} }, whole(s), s.item.folder);
  }
</script>

<div class="map" bind:clientWidth={width} bind:clientHeight={height}>
  <!-- The list has the same, also for the keyboard. -->
  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions, a11y_no_interactive_element_to_noninteractive_role -->
  <canvas bind:this={canvas} role="img" aria-label="Map of what takes up space" onpointermove={move} onpointerleave={leave} onclick={click} ondblclick={enter} oncontextmenu={context}></canvas>
  {#if drawn}
    <svg width={drawn.w} height={drawn.h} aria-hidden="true" style:--mark={mark}>
      {#if hover && !hover.extra}<path class="hover" d={outline(hover)} />{/if}
      {#each marks as spot, i (i)}<path class="under" d={outline(spot, 4)} /><path class="mark" d={outline(spot, 4)} />{/each}
    </svg>
  {/if}
  {#if hover}
    <div class="tip" bind:clientWidth={tipWide} bind:clientHeight={tipHigh} style:left="{tip.x}px" style:top="{tip.y}px">
      <strong>{hover.extra ? names[hover.path[0]] : hover.path.at(-1)}</strong>
      <span>{size(options.logical ? hover.item.logical : hover.item.size)}{hover.item.folder ? ` (${number(hover.item.files)})` : ''}</span>
      {#if hover.path.length > 1}<span class="path">{hover.path.slice(0, -1).join(' › ')}</span>{/if}
    </div>
  {/if}
</div>

<style>
  .map { position: relative; direction: ltr; height: 100%; min-height: 0; background: #2a2c31; border-radius: 6px; overflow: hidden; }
  canvas { display: block; position: absolute; inset: 0; width: 100%; height: 100%; }
  svg { position: absolute; inset: 0; pointer-events: none; }
  path { fill: none; stroke-linejoin: round; }
  .hover { stroke: rgb(255 255 255 / 0.75); stroke-width: 1; }
  .under { stroke: #000; stroke-width: 8; }
  .mark { stroke: var(--mark); stroke-width: 4; }
  .tip { position: fixed; z-index: 6; display: grid; width: max-content; max-width: min(320px, 100vw - 20px); max-height: 50vh; overflow: hidden; padding: 5px 10px; font-size: 12.5px; background: var(--raised); border: 1px solid var(--line); border-radius: 6px; pointer-events: none; overflow-wrap: anywhere; }
  .path { color: var(--muted); }
</style>
