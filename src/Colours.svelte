<script>
  import { untrack } from 'svelte';
  import { usualLook } from './format.js';

  /** What the map looks like; every change shows right away. */
  let { look = $bindable(), close } = $props();

  const sliders = [
    ['brightness', 'Brightness', 0.4, 1.8],
    ['height', 'Height of the cushions', 0, 3],
    ['flatter', 'Height in deeper folders', 0.4, 1],
    ['x', 'Light from left to right', -8, 8],
    ['y', 'Light from top to bottom', -8, 8],
  ];
  let dialog = $state();
  $effect(() => untrack(() => dialog.showModal()));
</script>

<dialog bind:this={dialog} onclose={close} aria-labelledby="look-title">
  <h2 id="look-title">Colours of your own</h2>
  <div class="grid">
    {#each sliders as [key, text, min, max] (key)}
      <label>{text}<input type="range" {min} {max} step="0.02" bind:value={look[key]} /></label>
    {/each}
    <label class="check"><span><input type="checkbox" bind:checked={look.grid} />Lines between files</span><input type="color" aria-label="Colour of the lines" disabled={!look.grid} bind:value={look.gridColour} /></label>
    <label class="check">What you selected<input type="color" bind:value={look.mark} /></label>
  </div>
  <p class="muted">The types that take the most room, in this order; the last one is for all others.</p>
  <div class="colours">
    {#each look.colours as _, i (i)}<input type="color" aria-label="Colour {i + 1}" bind:value={look.colours[i]} />{/each}
  </div>
  <div class="row end">
    <button class="button" onclick={() => (look = structuredClone(usualLook))}>Usual colours</button>
    <button class="button primary" onclick={() => dialog.close()}>Done</button>
  </div>
</dialog>

<style>
  dialog { width: min(620px, 94vw); margin-top: 8px; padding: 14px 18px; border: 1px solid var(--line); border-radius: 10px; background: var(--raised); color: var(--fg); overflow: auto; }
  /* The map has to stay in sight. */
  dialog::backdrop { background: none; }
  .grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(170px, 1fr)); gap: 8px 18px; margin: 10px 0; align-items: end; }
  label { display: grid; gap: 2px; font-size: 13px; }
  .check { display: flex; align-items: center; justify-content: space-between; gap: 8px; }
  .check span { display: flex; align-items: center; gap: 8px; }
  input[type='range'] { width: 100%; padding: 0; accent-color: var(--action); }
  input[type='color'] { flex: none; width: 34px; height: 26px; padding: 2px; }
  p { font-size: 13px; }
  .colours { display: flex; flex-wrap: wrap; gap: 6px; margin: 8px 0; }
  .end { justify-content: flex-end; }
</style>
