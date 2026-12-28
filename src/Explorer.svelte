<script>
  import { onMount, tick, untrack } from 'svelte';
  import { invoke } from '@tauri-apps/api/core';
  import { listen } from '@tauri-apps/api/event';
  import Colours from './Colours.svelte';
  import Costs from './Costs.svelte';
  import FileIcon from './FileIcon.svelte';
  import Icon from './Icon.svelte';
  import Lost from './Lost.svelte';
  import Map from './Map.svelte';
  import Rights from './Rights.svelte';
  import Shadows from './Shadows.svelte';
  import Table from './Table.svelte';
  import { ask, attributes, bytes, date, forCore, inFiles, number, percent, second, size, time, usualLook, windows } from './format.js';
  import { tm } from './i18n.js';
  import { look, owner } from './icons.svelte.js';
  import { copy, filesItem, line, menu, openFile } from './menu.js';

  /** `target` is a folder to show, from another part of the app: { below }; `trend` draws the free space over time,
   * and `filter` says what is left out. */
  let { disk, ask: question, commands = [], filter = null, trend = null, full = $bindable(false), target = null, picked, opened } = $props();

  // svelte-ignore state_referenced_locally
  const place = disk.kind;
  const cloud = place === 'cloud';
  const saved = place === 'saved';
  // A phone has no letter: the app can only look at it.
  const device = place === 'device';
  const local = !cloud && !saved && !device;
  // A stick or a server can be slow, and a stick can be another one the next time.
  const keeps = ['fixed', 'cloud', 'saved'].includes(place);
  const canDelete = $derived(local || disk.service === 'dropbox' || disk.storage);

  const read = (name, otherwise) => {
    try {
      return { ...otherwise, ...JSON.parse(localStorage.getItem(name)) };
    } catch {
      return otherwise;
    }
  };
  const write = (name, value) => {
    try {
      localStorage.setItem(name, JSON.stringify(value));
    } catch {
      // Too large: then there is nothing to remember.
      localStorage.removeItem(name);
    }
  };

  let view = $state(read('map', { view: 'squares', cushions: true, frames: false, free: false, unknown: false, logical: false, tone: 'classic', types: true, map: true, together: false, levels: false, seconds: false, exact: false, lines: false, stripes: false, folders: true, look: usualLook }));
  let colouring = $state(false);
  const own = $derived(view.tone === 'own');
  const style = $derived({ tone: own ? 'classic' : view.tone, own: own ? forCore($state.snapshot(view.look)) : null });
  let layout = $state(read('layout', { map: 0.42, types: 330 }));
  let widths = $state(read('widths', {}));
  let hidden = $state(read('columns', { items: true, folders: true, attributes: true, owner: true }));
  $effect(() => write('map', view));
  $effect(() => write('layout', layout));
  $effect(() => write('widths', widths));
  $effect(() => write('columns', hidden));

  let tab = $state('all');
  let kids = $state.raw({}); // what is in the folders that were opened, by key
  let open = $state.raw(new Set(['/']));
  let whole = $state.raw(null); // what the disk adds up to
  let types = $state.raw([]);
  let highlight = $state(null);
  let zoomed = $state.raw([]); // the folder that the map shows
  let chosen = $state.raw([]);
  let sort = $state({ by: 'size', down: true });
  let sorts = $state({ by: 'size', down: true });
  let chosenTypes = $state.raw([]);
  let version = $state(0);
  let loading = $state(false);
  let paused = $state(false);
  let files = $state(0);
  let message = $state.raw(null);
  let question_ = $state.raw(null); // what the dialog asks: { title, names, note, yes, run }
  let dialog = $state();
  let table = $state();
  let height = $state(700);
  let width = $state(800);
  let tabsWide = $state(0);
  let linksWide = $state(0);
  let special = $state.raw([]); // tabs that only appear when somebody asks for them
  let rightsOf = $state.raw([]);
  let since = $state(0); // earlier changes do not show any more
  let watched = $state(''); // a part of the path, among the changes
  let elevated = $state(true);

  let largest = $state.raw(null);
  let groups = $state.raw(null);
  let shut = $state.raw(new Set());
  let compared = $state.raw(null); // while looking for files that are the same
  let smallest = $state(1);
  let wish = $state({ text: '', regex: false, case: false, what: 'all', smallest: 0, largest: 0, owner: '' });
  let found = $state.raw(null);
  let searching = $state(false);
  let events = $state.raw([]);

  const fail = (e) => (message = { text: tm(e), error: true });
  const tell = (text) => (message = { text });
  const call = (name, args = {}) => invoke(name, { disk: ask(disk), ...args });
  // The files of a folder as one row; no name has this in it.
  const BUNDLE = '\n\0';
  const keyOf = (path) => `/${path.join('\n')}`;
  const measure = $derived(view.logical ? 'logical' : 'size');
  const top = $derived(local ? disk.id : disk.name);

  // What was on the disk the last time, also from before a restart: something to look at right away.
  // svelte-ignore state_referenced_locally
  const memory = `listing ${ask(disk)}`;

  async function load(path, fresh = false) {
    const listing = await call('browse', { below: path, fresh });
    if (!path.length) whole = listing;
    kids = { ...kids, [keyOf(path)]: listing.items };
    return listing;
  }

  /** Everything that is shown, again; `fresh` looks at the disk first. */
  async function refresh(fresh = true) {
    loading = true;
    try {
      const listing = await load([], fresh);
      if (place === 'fixed' || cloud) write(memory, { ...listing, items: listing.items.slice(0, 1000) });
      const paths = [...open].filter((k) => k !== '/' && !k.endsWith(BUNDLE)).map((k) => k.slice(1).split('\n'));
      const gone = [];
      await Promise.all(paths.map((p) => load(p).catch(() => gone.push(keyOf(p)))));
      if (gone.length) open = new Set([...open].filter((k) => !gone.includes(k)));
      if (zoomed.length && !(await call('browse', { below: zoomed, fresh: false }).catch(() => null))) zoomed = [];
      if (tab === 'largest') await showLargest();
      else largest = null;
      types = await call('types', { below: zoomed, ...style });
      version++;
    } catch (e) {
      fail(e);
    }
    loading = false;
  }

  async function start() {
    if (place !== 'saved') {
      const before = read(memory, null);
      if (before?.items) {
        whole = before;
        kids = { '/': before.items };
      }
    }
    const begin = Date.now();
    await refresh(false);
    // That was the last known state, unless it had to be measured just now.
    if (Date.now() - begin < 1500 && whole && !saved) refresh(true);
  }

  async function zoom(path) {
    const last = zoomed;
    zoomed = path;
    try {
      types = await call('types', { below: path, ...style });
    } catch (e) {
      if (zoomed === path) zoomed = last;
      fail(e);
    }
  }

  // The colours of the list are those of the map.
  let last = untrack(() => JSON.stringify(style));
  $effect(() => {
    const now = JSON.stringify(style);
    if (now === last) return;
    // Not for every step of a slider.
    const timer = setTimeout(() => ((last = now), whole && zoom(zoomed)), 80);
    return () => clearTimeout(timer);
  });

  // Something else is left out now: the disk is read again.
  const filtered = $derived(!!filter && Object.values({ ...filter, regex: false }).some(Boolean));
  let before = untrack(() => JSON.stringify(filter));
  $effect(() => {
    const now = JSON.stringify(filter);
    if (now !== before) untrack(() => ((before = now), whole && !saved && refresh(false)));
  });
  /** Never counts this again, until the settings say otherwise. */
  async function leaveOut(path, folder) {
    try {
      const { settings } = await invoke('status');
      const key = folder ? 'skip_folders' : 'skip_files';
      const text = settings.filter.regex ? `^${(folder ? fullPath(path) : path.at(-1)).replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}$` : fullPath(path);
      settings.filter[key] = [...settings.filter[key].split('\n').filter((l) => l.trim()), text].join('\n');
      await invoke('save_settings', { settings });
      tell('Left out from now on. The settings show everything that is left out.');
    } catch (e) {
      fail(e);
    }
  }

  /** Opens the folders on the way and selects this. */
  async function reveal(path) {
    if (tab !== 'all') tab = 'all';
    try {
      const ways = path.slice(0, -1).map((_, i) => path.slice(0, i + 1));
      await Promise.all(ways.filter((w) => !kids[keyOf(w)]).map((w) => load(w)));
      open = new Set([...open, '/', ...ways.map(keyOf), ...(view.together ? [keyOf(path.slice(0, -1)) + BUNDLE] : [])]);
      chosen = [keyOf(path)];
      await tick();
      table?.show(keyOf(path));
    } catch (e) {
      fail(e);
    }
  }

  $effect(() => {
    const below = target?.below;
    if (below) untrack(() => (zoom(below), below.length && reveal(below)));
  });

  async function toggle(row) {
    if (row.group !== undefined && !row.path) {
      const next = new Set(shut);
      if (!next.delete(row.key)) next.add(row.key);
      shut = next;
      return;
    }
    const next = new Set(open);
    if (!next.delete(row.key)) {
      if (!row.bundle) {
        if (!kids[row.key]) await load(row.path).catch(fail);
        if (!kids[row.key]) return;
      }
      next.add(row.key);
    }
    open = next;
  }

  const value = {
    name: (r) => r.name,
    share: (r) => r.share,
    percent: (r) => r.share,
    size: (r) => r.item.size,
    logical: (r) => r.item.logical,
    items: (r) => (r.item.files ?? 0) + (r.item.folders ?? 0),
    files: (r) => r.item.files ?? 0,
    folders: (r) => r.item.folders ?? 0,
    changed: (r) => r.item.changed ?? 0,
    attributes: (r) => attributes(r.item.attributes ?? 0),
    owner: (r) => (r.path && !r.quiet ? owner(disk, r.path) : ''),
    folder: (r) => (r.path ?? []).slice(0, -1).join('\n'),
    kind: (r) => (r.path && !r.quiet ? kindOf(r) : ''),
  };
  function ordered(rows) {
    const get = sort.by === 'size' ? value[measure] : (value[sort.by] ?? value.size);
    const sign = sort.down ? -1 : 1;
    const compare = (a, b) => (typeof a === 'string' ? a.localeCompare(b, undefined, { numeric: true, sensitivity: 'base' }) : a - b);
    // Folders, then the files, and what is neither of them last.
    const group = (r) => (!view.folders ? 0 : r.quiet ? 3 : r.bundle ? 1 : r.item.folder ? 0 : 2);
    const values = rows.map((row) => ({ row, v: get(row), group: group(row) }));
    return values.sort((a, b) => a.group - b.group || sign * compare(a.v, b.v)).map((x) => x.row);
  }

  // Of a deep folder only the last names are in the bar below, as many as fit; the dots stand for the others.
  const skipped = $derived.by(() => {
    let room = width * 0.62 - 60 - top.length * 8;
    let i = zoomed.length;
    while (i > 0 && (room -= Math.min(200, zoomed[i - 1].length * 7.5) + 30) > 0) i--;
    return Math.min(i, zoomed.length - 1);
  });

  // The folder on the map, or all of it.
  const counted = $derived.by(() => {
    if (!zoomed.length) return { files: whole.files, size: whole.total, logical: whole.logical };
    const add = (key) => types.reduce((sum, t) => sum + t[key], 0);
    return { files: add('files'), size: add('size'), logical: add('logical') };
  });

  const kindOf = (r) => look(disk, r.path, r.item.folder, r.item.attributes).kind ?? '';

  const unknownName = $derived(filtered ? 'Left out, or cannot be read' : 'System data that cannot be read');
  // Only known for the disk as a whole.
  const unknown = $derived(whole && place === 'fixed' ? Math.max(0, disk.total - disk.free - whole.total) : 0);

  const tree = $derived.by(() => {
    if (!whole) return [];
    const list = [];
    const extra = [];
    if (view.free && local) extra.push(['free', 'Free space', disk.free]);
    if (unknown > 0.001) extra.push(['unknown', unknownName, unknown]);
    const all = whole[measure === 'size' ? 'total' : 'logical'] + extra.reduce((sum, e) => sum + e[2], 0);
    const root = { name: top, folder: true, size: all, logical: whole.logical, files: whole.files, folders: whole.folders, changed: whole.changed };
    const isOpen = open.has('/');
    list.push({ key: '/', name: top, path: [], item: root, depth: 0, share: 1, opens: true, open: isOpen });
    function add(path, depth, sum) {
      let rows = (kids[keyOf(path)] ?? []).map((item) => {
        const own = [...path, item.name];
        const key = keyOf(own);
        const opens = item.folder && (item.files > 0 || item.folders > 0);
        return { key, name: item.name, path: own, item, depth, share: item[measure] / (sum || 1), opens, open: opens && open.has(key) };
      });
      const files = view.together ? rows.filter((r) => !r.item.folder) : [];
      if (files.length > 1 && files.length < rows.length) {
        rows = rows.filter((r) => r.item.folder);
        const key = keyOf(path) + BUNDLE;
        const item = { folder: true, files: files.length, changed: 0, size: 0, logical: 0 };
        for (const { item: f } of files) (item.size += f.size), (item.logical += f.logical), (item.changed = Math.max(item.changed, f.changed ?? 0));
        rows.push({ key, name: 'Files', item, depth, share: item[measure] / (sum || 1), opens: true, open: open.has(key), bundle: files });
      }
      if (!path.length) rows.push(...extra.map(([key, name, gb]) => ({ key, name, item: { size: gb, logical: gb }, depth, share: gb / all, quiet: true })));
      for (const row of ordered(rows)) {
        list.push(row);
        if (row.open && row.bundle) list.push(...ordered(row.bundle).map((r) => ({ ...r, depth: depth + 1 })));
        else if (row.open) add(row.path, depth + 1, row.item[measure]);
      }
    }
    if (isOpen) add([], 1, all);
    return list;
  });

  const flat = (items) =>
    ordered(items.map((item) => {
      const path = [...(item.below ?? []), item.name];
      return { key: keyOf(path), name: item.name, path, item, share: item[measure] / (whole?.[measure === 'size' ? 'total' : 'logical'] || 1) };
    }));

  const twins = $derived.by(() => {
    const list = [];
    const all = (groups ?? []).map((g, i) => ({ g, key: `group ${i}`, name: g.files[0].at(-1), item: { size: g.size * (g.files.length - 1), logical: g.size, files: g.files.length } }));
    for (const { g, key, name, item } of ordered(all)) {
      list.push({ key, name, item, group: g, depth: 0, opens: true, open: !shut.has(key), hash: g.hash });
      if (!shut.has(key)) for (const path of g.files) list.push({ key: keyOf(path), name: path.at(-1), path, item: { size: g.size, logical: g.size }, group: g, depth: 1 });
    }
    return list;
  });

  const watching = $derived.by(() => {
    const text = watched.trim();
    try {
      const pattern = new RegExp(text, 'i');
      return (path) => pattern.test(path) || path.toLowerCase().includes(text.toLowerCase());
    } catch {
      return (path) => path.toLowerCase().includes(text.toLowerCase());
    }
  });
  const changes = { made: 'Made', changed: 'Changed', renamed: 'Renamed', deleted: 'Deleted' };
  const happened = $derived(
    events.toReversed().filter((e) => e.number > since && watching(e.path)).map((e) => {
      const path = e.path.slice(disk.id.length).split(/[\\/]/).filter(Boolean);
      return { key: String(e.number), name: path.at(-1) ?? e.path, path, item: { folder: false }, event: e };
    })
  );

  const rows = $derived({ all: () => tree, largest: () => flat(largest?.items ?? []), duplicates: () => twins, search: () => flat(found?.items ?? []), changes: () => happened }[tab]?.() ?? []);
  const picks = $derived.by(() => {
    const set = new Set(chosen);
    return rows.filter((r) => set.has(r.key) && r.path && !r.quiet);
  });
  const sum = $derived(picks.reduce((total, r) => total + (r.item[measure] ?? 0), 0));

  const every = {
    name: { title: 'Name', width: 300, least: 160, rank: 0, start: true },
    folder: { title: 'Folder', width: 320, least: 90, rank: 2, start: true, text: (r) => value.folder(r).replaceAll('\n', ' › ') },
    share: { title: 'Share', width: 120, least: 56, rank: 3, start: true, bar: true },
    percent: { title: 'Percentage', width: 84, least: 80, rank: 4, text: (r) => `${percent(r.share)}%` },
    size: { title: 'Size on disk', width: 108, least: 92, rank: 1, text: (r) => size(r.item.size) },
    logical: { title: 'Size', width: 82, least: 64, rank: cloud || device ? 1 : 7, text: (r) => size(r.item.logical) },
    items: { title: 'Items', width: 80, least: 80, rank: 8, text: (r) => count(value.items(r), r) },
    files: { title: 'Files', width: 80, least: 80, rank: 6, text: (r) => count(r.item.files, r) },
    folders: { title: 'Folders', width: 76, least: 72, rank: 10, text: (r) => count(r.item.folders, r) },
    changed: { title: 'Changed', width: 110, least: 104, rank: 5, text: (r) => date(r.item.changed) },
    attributes: { title: 'Attributes', width: 76, least: 46, rank: 11, start: true, text: (r) => value.attributes(r) },
    kind: { title: 'Type', width: 160, least: 110, rank: 9, start: true, text: (r) => value.kind(r) },
    owner: { title: 'Owner', width: 190, least: 120, rank: 12, start: true, text: (r) => value.owner(r) },
    copies: { title: 'Copies', width: 70, least: 54, rank: 4, sorts: false, text: (r) => (r.path ? '' : number(r.group.files.length)) },
    win: { title: 'To win', width: 92, least: 70, rank: 3, sorts: false, text: (r) => (r.path ? '' : size(r.item.size)) },
    hash: { title: 'Fingerprint', width: 120, least: 90, rank: 13, start: true, sorts: false, text: (r) => r.hash ?? '' },
    time: { title: 'Time', width: 84, least: 70, rank: 2, start: true, sorts: false, text: (r) => time(r.event.time) },
    what: { title: 'Change', width: 100, least: 70, rank: 1, start: true, sorts: false, text: (r) => changes[r.event.what] },
  };
  const count = (n, r) => (r.quiet || n === undefined || n === null || !r.item.folder ? '' : number(n));
  const shown = {
    all: ['name', 'share', 'percent', 'size', 'logical', 'items', 'files', 'folders', 'changed', 'attributes', 'kind', 'owner'],
    largest: ['name', 'folder', 'share', 'percent', 'size', 'logical', 'changed', 'attributes', 'kind', 'owner'],
    search: ['name', 'folder', 'share', 'percent', 'size', 'logical', 'changed', 'attributes', 'kind', 'owner'],
    duplicates: ['name', 'folder', 'logical', 'copies', 'win', 'hash'],
    changes: ['name', 'what', 'time', 'folder'],
  };
  // These say nothing about something in the cloud or in a file.
  const useless = $derived([...(cloud || device ? ['size', 'attributes'] : []), ...(local ? [] : ['owner'])]);
  const possible = $derived((shown[tab] ?? ['name']).filter((k) => !useless.includes(k)));
  // Deep folders leave less room for the name.
  const deepest = $derived(tab === 'all' ? tree.reduce((most, r) => Math.max(most, r.depth), 0) : 0);
  const free = $derived(['all', 'largest', 'search'].includes(tab));
  // As exact as somebody wants it.
  const precise = $derived({
    ...(view.exact && { name: { least: 110 }, size: { width: 140, least: 124, text: (r) => bytes(r.item.size) }, logical: { width: 140, least: 124, text: (r) => bytes(r.item.logical) } }),
    ...(view.seconds && { changed: { width: 160, least: 148, text: (r) => second(r.item.changed) } }),
  });
  const columns = $derived(possible.filter((k) => !free || k === 'name' || !hidden[k]).map((key) => ({ key, ...every[key], ...precise[key], ...(key === 'name' && { width: every.name.width + 16 * Math.max(0, deepest - 4) }) })));

  const typeRows = $derived.by(() => {
    const total = types.reduce((all, t) => all + t[measure], 0) || 1;
    const get = { extension: (t) => t.extension, kind: (t) => t.kind, files: (t) => t.files }[sorts.by] ?? ((t) => t[measure]);
    const sign = sorts.down ? -1 : 1;
    return types
      .map((t) => ({ key: `.${t.extension}`, name: t.extension ? `.${t.extension}` : 'Without extension', ...t, share: t[measure] / total, kind: sorts.by === 'kind' ? describe(t.extension) : '' }))
      .sort((a, b) => sign * (typeof get(a) === 'string' ? get(a).localeCompare(get(b)) : get(a) - get(b)));
  });
  const describe = (extension) => look(disk, [extension ? `x.${extension}` : 'x'], false).kind ?? '';
  const typeColumns = $derived([
    { key: 'extension', title: 'Extension', width: 128, least: 84, rank: 0, start: true },
    { key: 'kind', title: 'Description', width: 150, least: 70, rank: 4, start: true, text: (r) => describe(r.extension) },
    { key: 'size', title: 'Size', width: 78, least: 72, rank: 1, text: (r) => size(r[measure]) },
    { key: 'share', title: 'Percentage', width: 84, least: 80, rank: 2, text: (r) => `${percent(r.share)}%` },
    { key: 'files', title: 'Files', width: 70, least: 66, rank: 3, text: (r) => number(r.files) },
  ]);
  function chooseType(row) {
    highlight = highlight === row.extension ? null : row.extension;
    if (highlight === null) chosenTypes = [];
  }

  async function showLargest() {
    largest = await call('largest', { below: [] });
  }

  /** The trend, from the miniature above the lists. */
  export const showTrend = () => choose('trend');

  async function choose(name) {
    tab = name;
    chosen = [];
    sort = { by: 'size', down: true };
    try {
      if (name === 'largest' && !largest) await showLargest();
    } catch (e) {
      fail(e);
    }
  }

  async function search(event) {
    event?.preventDefault();
    if (!wish.text.trim() && !wish.smallest && !wish.largest && !wish.owner.trim()) return;
    searching = true;
    message = null;
    try {
      found = await call('search', { below: [], wish: { ...$state.snapshot(wish), smallest: Number(wish.smallest) || 0, largest: Number(wish.largest) || 0 } });
    } catch (e) {
      fail(e);
    }
    searching = false;
  }

  async function compare() {
    compared = [0, 0, 0];
    message = null;
    try {
      groups = await call('duplicates', { below: [], smallest: Number(smallest) });
      shut = new Set();
    } catch (e) {
      if (String(e) !== 'Cancelled.') fail(e);
    }
    compared = null;
  }
  async function saveTwins() {
    const table = [['Name', 'Size', 'Fingerprint', 'Group'], ...groups.flatMap((g, i) => g.files.map((f) => [fullPath(f), String(Math.round(g.size * 1024 ** 3)), g.hash, String(i + 1)]))];
    if (await invoke('save_table', { name: 'duplicates.csv', rows: table }).catch(fail)) tell('Saved.');
  }
  const win = $derived((groups ?? []).reduce((all, g) => all + g.size * (g.files.length - 1), 0));

  // Follows what happens on the disk, only as long as somebody looks.
  $effect(() => {
    if (tab !== 'changes') return;
    let after = untrack(() => events.at(-1)?.number ?? 0);
    const look = async () => {
      const fresh = await call('events', { after }).catch((e) => (fail(e), []));
      if (!fresh.length) return;
      after = fresh.at(-1).number;
      events = [...events, ...fresh].slice(-1000);
    };
    look();
    const timer = setInterval(look, 1000);
    return () => clearInterval(timer);
  });

  // svelte-ignore state_referenced_locally
  const root = cloud ? '' : local ? disk.id : disk.name;
  const separator = cloud || root.startsWith('/') ? '/' : '\\';
  const fullPath = (path) => [root.replace(/[\\/]+$/, ''), ...path].join(separator);
  const show = (path) => call('reveal_folder', { below: path }).catch(fail);
  const launch = (path) => openFile(disk, path, () => show(path.slice(0, -1))).catch(fail);

  /** What came of a change to several files; `gone` are paths that are no copies any more. */
  async function finish(promise, text, gone = []) {
    loading = true;
    try {
      const outcome = await promise;
      if (outcome) {
        const failed = outcome.failed.slice(0, 5).map(([name, why]) => `${name} (${tm(why)})`);
        chosen = [];
        if (groups && outcome.done) {
          const left = new Set(gone.map(keyOf));
          const inside = (path) => path.some((_, i) => left.has(keyOf(path.slice(0, i + 1))));
          groups = groups.map((g) => ({ ...g, files: g.files.filter((f) => !inside(f)) })).filter((g) => g.files.length > 1);
        }
        await refresh(false);
        if (found && outcome.done) await search();
        message = { text: [outcome.done && text(outcome.done), failed.length && `Not done: ${failed.join(', ')}`].filter(Boolean).join(' '), error: failed.length > 0 };
      }
    } catch (e) {
      fail(e);
    }
    loading = false;
  }

  async function confirm(ask) {
    question_ = ask;
    await tick();
    dialog.showModal();
  }
  function answer(yes) {
    const { run } = question_;
    dialog.close();
    if (yes) run();
  }

  const paths = () => picks.filter((r) => r.path.length).map((r) => r.path);

  async function remove(items, forever) {
    if (!items.length || !canDelete) return;
    const stay = local ? await call('protected', { items }).catch(() => []) : [];
    if (stay.length) {
      message = { text: `Windows or this app needs this, so it stays: ${stay.slice(0, 5).map((i) => items[i].at(-1)).join(', ')}.`, error: true };
      items = items.filter((_, i) => !stay.includes(i));
      if (!items.length) return;
    }
    const synced = local && (await call('synced', { items }).catch(() => false));
    confirm({
      title: cloud ? `Delete from ${disk.name}?` : forever ? 'Delete permanently?' : 'Move to the recycle bin?',
      note: synced ? 'Synced folder: this also disappears from your other devices.' : (forever && local) || disk.storage ? 'You cannot get this back.' : '',
      names: items.map(fullPath),
      yes: cloud || forever ? 'Yes, delete' : 'Yes, move',
      run: () => finish(call('remove', { items, forever: forever && local }), (n) => (cloud || forever ? `Deleted: ${n}.` : `Moved to the recycle bin: ${n}. Empty it to get the space back.`), items),
    });
  }

  const compressions = [['ntfs', 'Standard'], ['xpress4k', 'XPRESS4K'], ['xpress8k', 'XPRESS8K'], ['xpress16k', 'XPRESS16K'], ['lzx', 'LZX']];
  const compress = (items, how) => finish(call('compress', { items, how }), (n) => (how === 'none' ? `Not compressed any more: ${n}.` : `Compressed: ${n}.`));

  async function rowMenu(event, row) {
    event.preventDefault();
    if (row.bundle) return menu(event, [[row.open ? 'Close' : 'Open', () => toggle(row)], ['Select all', () => ((open = new Set([...open, row.key])), (chosen = row.bundle.map((r) => r.key)))]]);
    if (row.quiet || !row.path) {
      if (row.group) menu(event, [[row.open ? 'Close' : 'Open', () => toggle(row)], ['Select all but the first', () => (chosen = row.group.files.slice(1).map(keyOf))]]);
      return;
    }
    const { path } = row;
    const folder = row.item.folder;
    const many = picks.length > 1;
    const items = paths();
    const near = !saved && !device && (await filesItem(event, disk, path, fail));
    const free = !local || items.length > (await call('protected', { items }).catch(() => [])).length;
    const system = local && windows && !many && path.length === 1 ? path[0].toLowerCase() : '';
    const others = row.group?.files.filter((f) => keyOf(f) !== row.key);
    menu(event, [
      !many && !folder && near && ['Open', () => launch(path)],
      !many && near,
      local && windows && ['Menu of File Explorer', () => explorerMenu(items.length ? items : [path]), new Set(items.map((i) => keyOf(i.slice(0, -1)))).size < 2],
      !many && cloud && !disk.storage && ['Show on the website', () => show(folder ? path : path.slice(0, -1))],
      !many && tab !== 'all' && ['Select in all files', () => reveal(path)],
      line,
      !many && ['Zoom in on the map', () => zoom(folder ? path : path.slice(0, -1))],
      !many && local && folder && ['Refresh this folder', () => finish(call('reread', { below: path }).then(() => ({ done: 0, failed: [] })), () => '')],
      line,
      ['Copy path', () => copy((many ? items : [path]).map(fullPath).join('\n')).catch(fail)],
      !many && local && ['Command prompt here', windows ? [['Command Prompt', () => call('prompt', { below: path, power: false }).catch(fail)], ['PowerShell', () => call('prompt', { below: path, power: true }).catch(fail)]] : () => call('prompt', { below: path, power: false }).catch(fail)],
      (row.item.attributes & 0x40000000) !== 0 && ['Show all names of this file', async () => {
        found = await call('names', { below: path }).catch(fail);
        if (found) (tab = 'search'), (chosen = []);
      }],
      !many && local && windows && ['Permissions', () => ((rightsOf = folder ? path : path.slice(0, -1)), openTab('rights'))],
      !many && local && windows && ['Properties', () => call('properties', { below: path }).catch(fail)],
      line,
      others?.length > 0 && ['Keep this one, make the other copies links to it', () => confirm({
        title: 'Replace the other copies by links?',
        note: 'The files stay where they are but share their content. A change in one is then a change in all.',
        names: others.map(fullPath),
        yes: 'Yes, replace',
        run: () => finish(call('link', { keep: path, items: others }), (n) => `Replaced: ${n}.`, others),
      })],
      local && items.length > 0 && ['Move to a folder', () => finish(call('move_items', { items }), (n) => `Moved: ${n}.`, items), free],
      local && windows && items.length > 0 && ['Compress', [...compressions.map(([how, name]) => [name, () => compress(items, how)]), line, ['Not compressed', () => compress(items, 'none')]], free],
      local && folder && !many && path.length > 0 && ['Empty this folder', () => emptyOut(path), free],
      local && items.length > 0 && ['More', [
        folder && !many && ['Give folders the date of their newest file', () => finish(call('tidy', { items, what: 'date' }), (n) => `Changed: ${n}.`)],
        windows && ['Forget that this came from the internet', () => finish(call('tidy', { items, what: 'unmark' }), (n) => `Changed: ${n}.`)],
        windows && !folder && !many && ['Let empty parts take no room', () => finish(call('tidy', { items, what: 'sparsify' }), (n) => `Changed: ${n}.`)],
        windows && !folder && !many && /\.vhdx?$/i.test(path.at(-1)) && ['Shrink this virtual disk', () => finish(call('tidy', { items, what: 'compact' }), (n) => `Shrunk: ${n}.`)],
      ], free],
      !many && local && path.length > 0 && ['Leave this out from now on', () => leaveOut(path, folder)],
      canDelete && !saved && items.length > 0 && [cloud ? `Delete from ${disk.name}` : 'Move to recycle bin', () => remove(items, false), free],
      local && items.length > 0 && ['Delete permanently', () => remove(items, true), free],
      system === 'pagefile.sys' && ['Change the virtual memory', tool('memory')],
      system === 'hiberfil.sys' && ['Turn off hibernation', hibernate],
      line,
      ...(local && !many ? commands.map((c, i) => c.name && c.line && [c.name, () => call('run_command', { below: path, number: i }).catch(fail)]) : []),
      line,
      !many && !saved && !device && path.length > 0 && ['Ask Claude about this', () => question(path.at(-1), path.slice(0, -1))],
    ]);
  }

  /** The menu of the system itself, with what other programs added to it. */
  async function explorerMenu(items) {
    try {
      const chosen = await call('explorer_menu', { items });
      if (chosen === 'delete') return cloud ? null : await remove(items, false);
      // Something may be gone, new or have another name now.
      if (!local || chosen === null || ['properties', 'copy', 'open', 'openas'].includes(chosen)) return;
      // They are all in one folder.
      const below = items[0].slice(0, -1);
      setTimeout(async () => {
        await call('reread', { below }).catch(() => {});
        refresh(false);
      }, 1500);
    } catch (e) {
      fail(e);
    }
  }

  /** Everything in it goes, the folder itself stays. */
  async function emptyOut(path) {
    const inside = await call('browse', { below: path, fresh: false }).catch(fail);
    if (inside?.items) remove(inside.items.map((i) => [...path, i.name]), false);
  }

  function act(what, row, event) {
    const { path } = row;
    if (what === 'refresh') return refresh();
    if (what === 'copy') return copy(paths().map(fullPath).join('\n')).catch(fail);
    if (what === 'remove') return remove(paths(), event.shiftKey);
    if (what === 'open' && row.opens && !row.open) return toggle(row);
    if (what === 'close') {
      if (row.opens && row.open) return toggle(row);
      const above = path?.length ? keyOf(path.slice(0, -1)) : '';
      if (tab === 'all' && above) (chosen = [above]), table.show(above);
      return;
    }
    if (what !== 'start') return;
    if (row.opens) toggle(row);
    else if (path && !row.quiet && !row.item.folder && !saved && !device) launch(path);
  }

  function columnMenu(event) {
    const fit = ['Fit columns to their content', () => table?.fit(), true];
    menu(event, [fit, ...(free ? [line, ...possible.filter((k) => k !== 'name').map((k) => [every[k].title, () => (hidden = { ...hidden, [k]: !hidden[k] }), true, !hidden[k]])] : [])]);
  }

  const below = (event) => {
    const r = event.currentTarget.getBoundingClientRect();
    return { clientX: r.left, clientY: r.bottom + 4, preventDefault() {} };
  };

  function viewMenu(event) {
    const kind = (name, text) => [text, () => (view.view = name), true, view.view === name];
    const flag = (name, text, on = true) => [text, () => (view[name] = !view[name]), on, view[name]];
    const flat = ['squares', 'rows'].includes(view.view);
    menu(below(event), [
      kind('squares', 'Squares'), kind('rows', 'Rows'), kind('hilbert', 'Hilbert curve'), kind('moore', 'Moore curve'), kind('sunburst', 'Sunburst'), kind('flame', 'Flame graph'),
      line,
      ['Colours', [['classic', 'Classic'], ['calm', 'Calm'], ['pastel', 'Pastel'], ['contrast', 'High contrast'], ['own', 'Colours of your own']].map(([name, text]) => [text, () => ((view.tone = name), (colouring = name === 'own')), true, view.tone === name])],
      flag('cushions', 'Cushions', !['sunburst', 'flame'].includes(view.view)), flag('frames', 'Names of folders', flat),
      local && flag('free', 'Free space'), place === 'fixed' && flag('unknown', unknownName),
      line,
      !cloud && !device && flag('logical', 'Count the length of files, not the room on the disk'),
      flag('types', 'Types of files'), flag('map', 'Map'),
      line,
      flag('together', 'Files of a folder together'), flag('levels', 'Another colour for each level'),
      ['List', [['Fit columns to their content', () => table?.fit(), true], line, flag('folders', 'Folders first'), flag('seconds', 'Time to the second'), flag('exact', 'Sizes in bytes'), flag('lines', 'Lines between rows and columns'), flag('stripes', 'Striped rows')]],
    ]);
  }

  function openTab(name) {
    if (!special.includes(name)) special = [...special, name];
    choose(name);
  }

  const tool = (name) => () => call('tool', { name }).catch(fail);
  const hibernate = () => confirm({ title: 'Turn off hibernation?', note: 'This removes the file hiberfil.sys. The computer can still sleep, but not hibernate or start up fast.', names: [], yes: 'Yes, turn off', run: tool('hibernate') });

  async function toolsMenu(event) {
    const at = below(event);
    const bin = local && windows ? await call('recycle_bin').catch(() => null) : null;
    menu(at, [
      ['Choose a folder', async () => { const p = await invoke('pick_folder').catch(fail); if (Array.isArray(p)) picked(...p); }],
      line,
      whole && !cloud && ['Storage costs', () => openTab('costs')],
      local && windows && whole && ['Permissions', () => ((rightsOf = zoomed), openTab('rights'))],
      local && windows && place !== 'network' && ['Recover deleted files', () => openTab('lost')],
      windows && place === 'fixed' && ['Shadow copies', () => openTab('shadows')],
      line,
      whole && ['Save list', () => call('save_list', { below: zoomed, name: 'files.csv' }).then((done) => done && tell('Saved.')).catch(fail)],
      ['Open saved list', async () => { loading = true; const p = await invoke('load_list').catch(fail); loading = false; if (Array.isArray(p)) opened(...p); }],
      line,
      local && windows && place !== 'network' && ['Open recycle bin', tool('bin')],
      bin?.[0] > 0 && [`Empty recycle bin (${size(bin[1])})`, () => call('empty_recycle_bin').then(() => refresh()).catch(fail)],
      ...(local && windows
        ? [
            line,
            ['Disk Cleanup', tool('cleanup')],
            ['Open storage settings', tool('storage')],
            ['Installed apps', tool('programs')],
            ['Optimise drives', tool('defragment')],
            ['Restore points and shadow copies', tool('restore')],
            ['User profiles', tool('profiles')],
            ['Check the disk for errors', tool('check')],
            ['Clean up old Windows components', tool('components')],
            ['Turn off hibernation', hibernate],
            line,
            !elevated && ['Start again as administrator', () => invoke('elevate').catch(fail)],
          ]
        : []),
    ]);
  }

  /** Drags the line between two parts. */
  function drag(event, set) {
    event.preventDefault();
    const box = event.currentTarget.closest('.explorer').getBoundingClientRect();
    const rtl = document.documentElement.dir === 'rtl';
    const move = (e) => set({ x: rtl ? e.clientX - box.left : box.right - e.clientX, y: box.bottom - e.clientY, box });
    const stop = () => (removeEventListener('pointermove', move), removeEventListener('pointerup', stop));
    addEventListener('pointermove', move);
    addEventListener('pointerup', stop);
  }
  const limit = (n, low, high) => Math.min(high, Math.max(low, n));
  const setMap = ({ y, box }) => (layout.map = limit(y / box.height, 0.12, 0.75));
  const setTypes = ({ x, box }) => (layout.types = limit(x, 160, box.width - 260));
  const arrows = (event, set, now) => {
    const by = { ArrowUp: 1, ArrowLeft: 1, ArrowDown: -1, ArrowRight: -1 }[event.key];
    if (by) (event.preventDefault(), set(now, by));
  };

  const tabs = $derived([
    ['all', 'All files'],
    ['largest', 'Largest files'],
    local && ['duplicates', 'Duplicates'],
    ['search', 'Search'],
    place === 'fixed' && ['changes', 'Changes'],
    trend && ['trend', 'Trend'],
    special.includes('costs') && ['costs', 'Storage costs'],
    special.includes('rights') && ['rights', 'Permissions'],
    special.includes('lost') && ['lost', 'Deleted files'],
    special.includes('shadows') && ['shadows', 'Shadow copies'],
  ].filter(Boolean));
  // These do not need a measured disk, and take all the room.
  const alone = $derived(['trend', 'lost', 'shadows', 'costs', 'rights'].includes(tab));
  const narrow = $derived(tabsWide + linksWide + 24 > width);
  const typesWide = $derived(Math.round(Math.min(layout.types, width * 0.38)));
  const mapHigh = $derived(Math.round(Math.max(80, Math.min(height * layout.map, height - 250))));

  onMount(() => {
    if (keeps) start();
    invoke('is_elevated').then((e) => (elevated = e));
    // Something went through the conversation with Claude.
    const removed = (e) => e.detail === disk.key && whole && refresh(false);
    addEventListener('removed', removed);
    const stops = [listen('scanned', (e) => (files = e.payload[0])), listen('worked', (e) => compared && (compared = e.payload))];
    return () => {
      removeEventListener('removed', removed);
      if (paused) call('pause', { on: false });
      invoke('cancel_browse');
      invoke('cancel_work');
      stops.forEach((s) => s.then((f) => f()));
    };
  });

  const pause = () => call('pause', { on: !paused }).then(() => (paused = !paused), fail);
  $effect(() => {
    if (!loading) paused = false;
  });
</script>

{#snippet name(r)}
  <span class="name" style:padding-inline-start="calc({r.depth ?? 0} * var(--step))">
    {#if r.opens}
      <!-- The keys to the right and the left do the same. -->
      <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
      <span class={['arrow', { open: r.open }]} onclick={(e) => (e.stopPropagation(), toggle(r))} ondblclick={(e) => e.stopPropagation()}><Icon name="right" /></span>
    {:else if tab === 'all' || tab === 'duplicates'}<span class="arrow"></span>{/if}
    {#if r.path && !r.quiet}<FileIcon place={disk} below={r.path} folder={r.item.folder} attributes={r.item.attributes} />
    {:else if r.group}<FileIcon place={disk} below={[r.name]} folder={false} />{:else if r.bundle}<Icon name="file" />{/if}
    <span class="text" title={r.name}>{r.name}</span>
  </span>
{/snippet}
{#snippet bar(r)}<span class="track"><span style:background={view.levels && r.depth !== undefined ? usualLook.colours[r.depth % 8] : undefined} style:width="{Math.min(100, 100 * r.share)}%"></span></span>{/snippet}
{#snippet extension(r)}
  <span class="name"><i style:background={r.colour}></i><FileIcon place={disk} below={[r.extension ? `x.${r.extension}` : 'x']} folder={false} /><span class="text">{r.name}</span></span>
{/snippet}

{#snippet names()}
  {#each tabs as [key, text] (key)}
    <button role="tab" aria-selected={tab === key} disabled={!whole && !['trend', 'lost', 'shadows', 'all'].includes(key)} onclick={() => choose(key)}>{text}</button>
  {/each}
{/snippet}

<section class="explorer" bind:clientHeight={height} bind:clientWidth={width}>
  <div class="tools">
    <!-- Only to know how wide they are. -->
    <div class="ghost" aria-hidden="true" inert><div class="tabs" bind:offsetWidth={tabsWide}>{@render names()}</div></div>
    {#if narrow}
      <select class="views" aria-label="What to show" value={tab} onchange={(e) => choose(e.currentTarget.value)}>
        {#each tabs as [key, text] (key)}<option value={key} disabled={!whole && !['trend', 'lost', 'shadows', 'all'].includes(key)}>{text}</option>{/each}
      </select>
    {:else}
      <div class="tabs" role="tablist">{@render names()}</div>
    {/if}
    <span class="grow"></span>
    <div class="links" bind:offsetWidth={linksWide}>
    {#if whole && loading}<span class="muted" role="status">Updating</span>{/if}
    <button class="link" onclick={viewMenu}>View</button>
    <button class="link" onclick={toolsMenu}>Tools</button>
    <span class="icons">
      {#if whole}<button class="icon" disabled={loading} aria-label="Refresh" title="Refresh" onclick={() => refresh()}><Icon name="refresh" /></button>{/if}
      {#if !saved}<button class="icon" aria-label={full ? 'Smaller' : 'Larger'} title={full ? 'Smaller' : 'Larger'} onclick={() => (full = !full)}><Icon name={full ? 'smaller' : 'larger'} /></button>{/if}
    </span>
    </div>
  </div>
  {#if message}
    <p class={['message', { error: message.error }]} role={message.error ? 'alert' : 'status'}>
      <span class="grow">{message.text}</span><button class="link" onclick={() => (message = null)}>Close</button>
    </p>
  {/if}
  {#if alone}
    <div class="alone">
      {#if tab === 'trend'}{@render trend?.()}
      {:else if tab === 'costs'}<Costs {call} below={zoomed} {version} {fail} />
      {:else if tab === 'rights'}{#key rightsOf}<Rights {disk} {call} below={rightsOf} {fullPath} menu={rowMenu} {fail} {tell} />{/key}
      {:else if tab === 'shadows'}<Shadows {call} {elevated} {confirm} {fail} {tell} />
      {:else}<Lost {disk} {call} {elevated} {confirm} {fail} {tell} />{/if}
    </div>
  {:else if !whole}
    <div class="wait">
      {#if loading}
        <p class="muted" role="status">{[
          `Files measured: ${number(files)}.`,
          place === 'fixed' && 'After this first time it is almost immediate.',
          cloud && 'Only the first time takes a minute or more. It goes on when you leave this page.',
        ].filter(Boolean).join(' ')}</p>
        {#if local}<button class="button" onclick={pause}>{paused ? 'Continue' : 'Pause'}</button>{/if}
      {:else if !keeps}
        <p class="muted">Measuring reads every folder on this drive, which can take a while.</p>
        <button class="button" onclick={() => refresh()}>Measure</button>
      {/if}
    </div>
  {:else}
    {#if tab === 'search'}
      <form class="ask" onsubmit={search}>
        <input class="grow" type="search" aria-label="Search" placeholder="Part of the name, or *.mp4" bind:value={wish.text} />
        <select aria-label="What to search" bind:value={wish.what}>
          <option value="all">Files and folders</option><option value="files">Files</option><option value="folders">Folders</option>
        </select>
        <label>From <input class="short" type="number" min="0" step="any" bind:value={wish.smallest} /> MB</label>
        <label>To <input class="short" type="number" min="0" step="any" bind:value={wish.largest} /> MB</label>
        {#if local}<input class="owner" type="search" aria-label="Part of the owner" placeholder="Part of the owner" bind:value={wish.owner} />{/if}
        <label><input type="checkbox" bind:checked={wish.case} />Match case</label>
        <label><input type="checkbox" bind:checked={wish.regex} />Regular expression</label>
        <button class="button" disabled={searching}>Search</button>
        {#if found}<span class="muted">Found: {number(found.count)}</span>{/if}
      </form>
    {:else if tab === 'duplicates'}
      <div class="ask">
        <label>Files from <input class="short" type="number" min="0" step="any" bind:value={smallest} disabled={!!compared} /> MB</label>
        {#if compared}
          <button class="button" onclick={() => invoke('cancel_work')}>Cancel</button>
          <span class="muted" role="status">Files compared: {number(compared[0])} of {number(compared[1])} ({size(compared[2])})</span>
        {:else}
          <button class="button" onclick={compare}>Find duplicates</button>
          {#if groups?.length}<button class="button" onclick={saveTwins}>Save list</button>{/if}
          <span class="muted">{groups ? (groups.length ? `To win: ${size(win)}` : 'There are no duplicates.') : 'Compares the content of files. Files that are only online are left out.'}</span>
        {/if}
      </div>
    {:else if tab === 'changes'}
      <div class="ask">
        <input class="grow" type="search" aria-label="Search" placeholder="Part of the path" bind:value={watched} />
        <button class="button" disabled={!events.length} onclick={() => (since = events.at(-1).number)}>Clear</button>
      </div>
    {/if}
    <div class="lists" style:grid-template-columns={view.types ? `minmax(0, 1fr) 8px ${typesWide}px` : 'minmax(0, 1fr)'}>
      {#key tab}
        <Table bind:this={table} label="What takes up space" {columns} {rows} first={name} {bar} bind:sort bind:chosen bind:widths lines={view.lines} stripes={view.stripes} {act} menu={rowMenu} headMenu={columnMenu} />
      {/key}
      {#if view.types}
        <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
        <div class="split across" role="separator" aria-orientation="vertical" aria-label="Width of the types" aria-valuenow={Math.round(layout.types)} tabindex="0" onpointerdown={(e) => drag(e, setTypes)} onkeydown={(e) => arrows(e, (_, by) => (layout.types = limit(layout.types + 20 * by, 160, 700)))}></div>
        <Table label="Types of files" columns={typeColumns} rows={typeRows} first={extension} bind:sort={sorts} bind:chosen={chosenTypes} multiple={false} choose={chooseType} />
      {/if}
    </div>
    {#if view.map}
      <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
      <div class="split" role="separator" aria-orientation="horizontal" aria-label="Height of the map" aria-valuenow={Math.round(layout.map * 100)} tabindex="0" onpointerdown={(e) => drag(e, setMap)} onkeydown={(e) => arrows(e, (_, by) => (layout.map = limit(layout.map + 0.04 * by, 0.12, 0.75)))}></div>
      <div class="low" style:height="{mapHigh}px">
        <Map {disk} below={zoomed} options={{ view: view.view, cushions: view.cushions, frames: view.frames, free: view.free, unknown: view.unknown, logical: view.logical, ...style }} mark={own ? view.look.mark : undefined} unknown={unknownName} {highlight} chosen={picks.map((r) => r.path)} {version} choose={reveal} {zoom} menu={(e, path, folder) => rowMenu(e, { key: keyOf(path), path, item: { folder } })} {fail} />
      </div>
    {/if}
    <div class="status">
      <nav aria-label="Folder on the map">
        <button class="link" disabled={!zoomed.length} onclick={() => zoom([])}>{top}</button>
        {#if skipped > 0}
          <Icon name="right" />
          <button class="link" title={zoomed.slice(0, skipped).join(' / ')} onclick={() => zoom(zoomed.slice(0, skipped))}>…</button>
        {/if}
        {#each zoomed.slice(Math.max(0, skipped)) as part, n (n)}
          {@const i = n + Math.max(0, skipped)}
          <Icon name="right" />
          <button class="link" title={part} disabled={i === zoomed.length - 1} onclick={() => zoom(zoomed.slice(0, i + 1))}>{part}</button>
        {/each}
      </nav>
      {#if zoomed.length}<button class="link" onclick={() => zoom(zoomed.slice(0, -1))}>Zoom out</button>{/if}
      <span class="grow"></span>
      {#if filtered && !saved && !cloud}<span class="muted">The settings leave something out</span>{/if}
      {#if picks.length > 1}<span>Chosen: {number(picks.length)} ({size(sum)})</span>
      {:else}<span class="muted">Files: {number(counted.files)}, {size(counted[measure])}</span>{/if}
    </div>
  {/if}
</section>

{#if colouring}<Colours bind:look={view.look} close={() => (colouring = false)} />{/if}

<dialog bind:this={dialog} oncancel={() => {}} aria-labelledby="dialog-title">
  {#if question_}
    <h2 id="dialog-title">{question_.title}</h2>
    {#if question_.names.length}
      <ul>{#each question_.names.slice(0, 100) as n (n)}<li>{n}</li>{/each}</ul>
      {#if question_.names.length > 100}<p class="muted">And more: {number(question_.names.length - 100)}</p>{/if}
    {/if}
    {#if question_.note}<p class="note"><Icon name="alert" />{question_.note}</p>{/if}
    <div class="row end">
      <button class="button" onclick={() => answer(false)}>Cancel</button>
      <button class="button primary" onclick={() => answer(true)}>{question_.yes}</button>
    </div>
  {/if}
</dialog>

<style>
  .explorer { display: flex; flex-direction: column; gap: 8px; height: 100%; min-height: 0; min-width: 0; }
  .tools { flex: none; position: relative; display: flex; align-items: center; gap: 8px; }
  .links { flex: none; display: flex; align-items: center; gap: 16px; white-space: nowrap; }
  .icons { display: flex; gap: 2px; }
  .ghost { position: absolute; width: 0; height: 0; overflow: hidden; visibility: hidden; }
  .ghost .tabs { width: max-content; }
  .views { min-width: 0; padding: 4px 8px; }
  .alone { flex: 1; min-height: 0; }
  .message { flex: none; max-height: 84px; overflow: auto; display: flex; gap: 12px; max-width: none; padding: 6px 12px; border-radius: 6px; background: var(--side); overflow-wrap: anywhere; }
  .wait { display: grid; gap: 12px; justify-items: start; padding: 8px 0; }
  .ask { flex: none; }
  .ask .grow { min-width: 140px; }
  .ask .short { width: 68px; }
  .ask .owner { width: 140px; }
  .lists { flex: 1; min-height: 0; display: grid; grid-template-rows: minmax(0, 1fr); }
  .low { flex: none; }
  .split { flex: none; height: 6px; margin: -7px 0; z-index: 2; cursor: row-resize; border-radius: 3px; touch-action: none; }
  .split.across { height: auto; margin: 0; cursor: col-resize; }
  .split:hover, .split:focus-visible { background: var(--line); }
  .status { flex: none; display: flex; align-items: center; gap: 4px 14px; font-size: 13px; white-space: nowrap; overflow: hidden; }
  .status .muted { overflow: hidden; text-overflow: ellipsis; }
  nav { display: flex; align-items: center; gap: 4px; min-width: 0; overflow: hidden; }
  nav .link { overflow: hidden; text-overflow: ellipsis; }
  nav .link:disabled { color: var(--fg); opacity: 1; text-decoration: none; }
  nav :global(svg) { width: 12px; height: 12px; color: var(--muted); }
  .link:disabled { cursor: default; }
  .name { display: flex; align-items: center; gap: 5px; height: 24px; min-width: 0; }
  .name > :global(svg) { width: 16px; height: 16px; color: var(--muted); }
  .text { overflow: hidden; text-overflow: ellipsis; }
  .arrow { flex: none; display: grid; place-items: center; width: 14px; height: 24px; }
  .arrow :global(svg) { width: 10px; height: 10px; color: var(--muted); }
  .open :global(svg) { transform: rotate(90deg); }
  :global([dir='rtl']) .arrow:not(.open) :global(svg) { transform: scaleX(-1); }
  .track { display: block; height: 12px; margin-top: 6px; background: var(--track); border-radius: 2px; overflow: hidden; }
  .track span { display: block; height: 100%; background: var(--accent); }
  i { flex: none; width: 12px; height: 12px; border-radius: 2px; }
  dialog { width: min(560px, 90vw); padding: 20px 22px; border: 1px solid var(--line); border-radius: 10px; background: var(--raised); color: var(--fg); }
  dialog::backdrop { background: rgb(0 0 0 / 0.35); }
  dialog ul { margin: 12px 0 0; padding: 0; list-style: none; max-height: 220px; overflow: auto; font-size: 13px; }
  dialog li { overflow-wrap: anywhere; padding: 3px 0; }
  .note { display: flex; gap: 8px; margin-top: 12px; }
  .end { justify-content: flex-end; margin-top: 18px; }
</style>
