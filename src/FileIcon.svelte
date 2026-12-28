<script>
  import Icon from './Icon.svelte';
  import { look } from './icons.svelte.js';

  let { place, below, folder, attributes } = $props();
  const icon = $derived(look(place, below, folder, attributes).icon);
</script>

{#if icon}<img src={icon} alt="" width="16" height="16" draggable="false" />{:else}<Icon name={folder ? 'folder' : 'file'} />{/if}

<style>
  img { flex: none; }
</style>
