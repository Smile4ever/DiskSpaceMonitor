import { SvelteMap } from 'svelte/reactivity';
import { invoke } from '@tauri-apps/api/core';
import { ask } from './format.js';

/** Files that bring an icon of their own. */
const own = /\.(exe|ico|lnk|scr|cur|ani|msc|cpl|url|appref-ms)$/i;
const ending = /[^.]\.([^. ]+)$/;
const known = new SvelteMap();
const asked = new Set();
let wanted = [];

async function fetch() {
  const now = wanted;
  wanted = [];
  for (const place of new Set(now.map((w) => w.place))) {
    const list = now.filter((w) => w.place === place);
    const items = list.map(({ below, folder, real }) => ({ below, folder, real }));
    const looks = await invoke('looks', { disk: ask(place), items, large: devicePixelRatio > 1 }).catch(() => []);
    looks.forEach((look, i) => known.set(list[i].key, look));
  }
}

/** The icon and the description that the system has for a file: { icon, kind }. Empty as long as they are not there yet. */
export function look(place, below, folder, attributes = 0) {
  const name = below.at(-1) ?? '';
  // A server can be slow, and a folder with an icon of its own is marked as read-only or system.
  const real = place.kind === 'fixed' && (folder ? !below.length || (attributes & 5) !== 0 : own.test(name));
  const key = real ? `${place.id}\n${below.join('\n')}` : folder ? '/' : (ending.exec(name)?.[1].toLowerCase() ?? '');
  if (!asked.has(key)) {
    asked.add(key);
    if (!wanted.length) setTimeout(fetch, 20);
    wanted.push({ key, place, below: real ? [...below] : [folder ? 'x' : key ? `x.${key}` : 'x'], folder, real });
  }
  return known.get(key) ?? {};
}

const owners = new SvelteMap();
const sought = new Set();
let missing = [];

/** Who owns a file; empty as long as that is not known yet. */
export function owner(place, below) {
  const key = `${place.id}\n${below.join('\n')}`;
  if (!sought.has(key)) {
    sought.add(key);
    if (!missing.length) {
      setTimeout(async () => {
        const now = missing;
        missing = [];
        const names = await invoke('owners', { disk: ask(place), paths: now.map((m) => m.below) }).catch(() => []);
        names.forEach((name, i) => owners.set(now[i].key, name ?? ''));
      }, 30);
    }
    missing.push({ key, below: [...below] });
  }
  return owners.get(key) ?? '';
}
