<script>
  import { onMount } from 'svelte';
  import { flip } from 'svelte/animate';
  import { invoke } from '@tauri-apps/api/core';
  import { ltr, tm } from './i18n.js';
  import { listen } from '@tauri-apps/api/event';
  import Chat from './Chat.svelte';
  import Clean from './Clean.svelte';
  import Connect from './Connect.svelte';
  import Explorer from './Explorer.svelte';
  import Icon from './Icon.svelte';
  import Place from './Place.svelte';
  import Settings from './Settings.svelte';
  import { ask as command, level, levels, size } from './format.js';
  import { filesItem, line, menu, noBrowserMenu } from './menu.js';
  import { dragging, shift, sortable, sorted } from './order.svelte.js';

  let status = $state(null);
  let error = $state('');
  let page = $state('place'); // place, add, clean, settings, saved
  let selected = $state(null);
  let cleaning = $state.raw(null); // the place of the clean-up page; it stays while you look elsewhere
  let cleanBusy = $state(false);
  let service = $state('dropbox'); // which one the page to add an account starts with
  let chatting = $state(false);
  // In a narrow window the conversation lies over the page: choosing another page then closes it.
  function uncover(e) {
    if (e.target.closest('button:not([aria-pressed])') && matchMedia('(max-width: 980px)').matches) chatting = false;
  }
  let full = $state(false); // whether the files have the whole page
  let target = $state.raw(null); // a folder to show: { key, below }
  let list = $state.raw(null); // a saved list that was opened
  let topic = $state.raw(null); // what the conversation is about: place, folder, and a question to send

  const disks = $derived(
    (status?.disks ?? []).map((d) => ({
      ...d,
      key: `disk ${d.id}`,
      name: ltr(d.kind === 'device' ? d.label : d.label && d.kind !== 'network' ? `${d.label} (${d.id})` : d.id),
      account: d.kind === 'network' ? ltr(d.label) : '',
    }))
  );
  const clouds = $derived(
    (status?.clouds ?? []).map((c) => ({ ...c, ...c.space, remote: c.id, kind: 'cloud', key: `cloud ${c.id}` }))
  );
  // The first time the list shows which services there are; later only what is connected.
  const listed = $derived([...disks, ...clouds.filter((c) => c.connected || (status.first && !c.storage))]);
  const groups = $derived(
    sorted(
      [['This computer', 'fixed'], ['Plugged in', 'removable'], ['Network', 'network'], ['Cloud', 'cloud']]
        .map(([title, kind]) => ({ title, key: `group ${kind}`, kind, list: listed.filter((p) => p.kind === kind || (kind === 'removable' && p.kind === 'device')) }))
        // The cloud stays, for its button to add an account.
        .filter((g) => g.list.length || g.kind === 'cloud'),
      (g) => g.key
    ).map((g) => ({ ...g, list: sorted(g.list, (p) => p.key) }))
  );
  const still = matchMedia('(prefers-reduced-motion: reduce)').matches;
  const place = $derived([...disks, ...clouds].find((p) => p.key === selected) ?? disks[0]);

  async function refresh() {
    try {
      status = await invoke('status');
      error = '';
    } catch (e) {
      error = tm(e);
    }
  }

  async function changed(remote) {
    await refresh();
    if (remote) open(`cloud ${remote}`);
  }

  function open(key) {
    selected = key;
    page = 'place';
  }

  function picked(disk, below) {
    const found = disks.find((d) => d.id === disk);
    if (!found) return;
    open(found.key);
    target = { key: found.key, below };
  }

  function opened(id, path) {
    list = { id, key: `saved ${Date.now()}`, kind: 'saved', name: path || 'Saved list' };
    page = 'saved';
  }

  /** Opens the conversation; with a name it asks about that file or folder right away. */
  function ask(name = null, below = [], about = place) {
    if (about?.kind === 'device' || (about?.kind === 'cloud' && !about.lists)) {
      about = disks.find((d) => d.kind === 'fixed');
      below = [];
    }
    topic = { place: about, below, question: name && `Why is "${name}" there, and can it go?` };
    chatting = true;
  }

  function clean() {
    // A running analysis stays; another place starts a new page.
    const usable = page !== 'place' || !place ? null : place.kind === 'fixed' || ((place.total || place.endless) && place.lists !== false) ? place : null;
    if (!cleanBusy && usable && !['removable', 'network', 'device'].includes(usable.kind)) cleaning = usable;
    cleaning ??= disks.find((d) => d.kind === 'fixed');
    page = 'clean';
  }

  let checking = $state({}); // per account, when the user asked for it: busy, done
  const seen = {};
  /** Asks one account for its free space, or all of them. */
  async function check(one = null) {
    const keys = (one ? [one] : clouds.filter((c) => c.connected)).map((p) => p.key);
    if (keys.some((k) => checking[k] === 'busy')) return;
    for (const k of keys) {
      clearTimeout(seen[k]);
      checking[k] = 'busy';
    }
    // Long enough to see that something happens.
    const asked = invoke('check_now', { id: one?.remote ?? null }).catch((e) => tm(e));
    const [wrong] = await Promise.all([asked, new Promise((done) => setTimeout(done, 700))]);
    await refresh();
    if (wrong) error = wrong;
    for (const k of keys) {
      checking[k] = wrong ? '' : 'done';
      seen[k] = setTimeout(() => (checking[k] = ''), 5000);
    }
  }

  const run = (name, args) => invoke(name, args).catch((e) => (error = tm(e)));

  const moves = (list, key) => {
    const keys = list.map((x) => x.key);
    return [
      ['Move up', () => shift(keys, key, -1), keys[0] !== key],
      ['Move down', () => shift(keys, key, 1), keys.at(-1) !== key],
    ];
  };

  function groupMenu(event, g) {
    menu(event, [g.kind === 'cloud' && ['Add account', () => (page = 'add')], line, ...moves(groups, g.key)]);
  }

  async function placeMenu(event, p, list) {
    const cloud = p.kind === 'cloud';
    const files = !cloud || (p.connected && p.lists);
    const known = p.total || p.endless;
    const inFiles = p.kind !== 'device' && (!cloud || p.connected) && (await filesItem(event, p, [], (e) => (error = tm(e))));
    menu(event, [
      cloud && !p.connected ? [`Connect ${p.name}`, () => open(p.key)] : ['Open', () => open(p.key)],
      inFiles,
      cloud && p.connected && !p.storage && ['Open website', () => run('reveal_folder', { disk: command(p), below: [] })],
      p.kind === 'fixed' && navigator.userAgent.includes('Windows') && ['Open recycle bin', () => run('tool', { name: 'bin', disk: command(p) })],
      cloud && p.connected && ['Check now', () => check(p), checking[p.key] !== 'busy'],
      cloud && p.connected && ['Check all', () => check(), !Object.values(checking).includes('busy')],
      line,
      // A running analysis of another place goes first.
      files && known && ['fixed', 'cloud'].includes(p.kind) && ['Free up space', () => cleanUp(p), !cleanBusy || cleaning?.key === p.key],
      files && known && p.kind !== 'device' && ['Ask Claude', () => ask(null, [], p)],
      line,
      ...moves(list, p.key),
    ]);
  }

  function cleanUp(p) {
    if (!cleanBusy) cleaning = p;
    page = 'clean';
  }

  onMount(() => {
    /** A folder that was chosen in the file manager. */
    const look = async () => {
      const asked = await invoke('asked').catch(() => null);
      if (asked) picked(...asked);
    };
    refresh().then(look);
    const stops = [listen('updated', refresh), listen('asked', look)];
    return () => stops.forEach((s) => s.then((f) => f()));
  });
</script>

<svelte:window oncontextmenu={noBrowserMenu} />

{#snippet entry(p, state, list)}
  {@const now = p.kind === 'cloud' && p.connected ? checking[p.key] : ''}
  <button class="entry" aria-keyshortcuts="Alt+ArrowUp Alt+ArrowDown" aria-current={page === 'place' && p.key === place?.key ? 'page' : undefined} onclick={() => open(p.key)} oncontextmenu={(e) => placeMenu(e, p, list)}>
    <Icon name={p.kind} />
    <span class="grow">
      <span class="name">{p.name}</span>
      {#if p.account}<span class="account" title={p.account}>{p.account}</span>{/if}
      {#if p.total}
        <span class={['bar', now]}><span class={state} style:width="{(100 * (p.total - p.free)) / p.total}%"></span></span>
        <span class="note">
          {size(p.free)} free
          {#if now === 'busy'}<span role="status">Checking</span>
          {:else if p.error}<span class="state"><Icon name="alert" />Check failed</span>
          {:else if now === 'done'}<span class="state checked" role="status"><Icon name="check" />Checked</span>
          {:else if state !== 'ok'}<span class={['state', state]}><Icon name="alert" />{levels[state].text}</span>{/if}
        </span>
      {:else if now === 'busy'}
        <span class="note" role="status">Checking</span>
      {:else if p.error}
        <span class="note">{p.refused ? 'Needs attention' : 'Check failed'}</span>
      {:else if p.endless}
        <span class="note">No limit</span>
      {:else}
        <span class="note">{p.connected ? 'Checking' : 'Not connected'}</span>
      {/if}
    </span>
    {#if p.kind === 'cloud' && !p.connected}<Icon name="plus" />{/if}
  </button>
{/snippet}

{#if status}
  <div class={['shell', chatting && 'chatting', full && page === 'place' && 'wide']}>
    <!-- svelte-ignore a11y_no_noninteractive_element_interactions, a11y_click_events_have_key_events -->
    <nav aria-label="Storage" onclick={uncover}>
      <div class="list places">
        {#each groups as g (g.key)}
          <section
            data-key={g.key}
            class={{ dragged: dragging() === g.key }}
            aria-label={g.title}
            animate:flip={{ duration: still ? 0 : 150 }}
            {@attach sortable('h2')}
          >
            <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
            <h2 title="Drag to change the order" oncontextmenu={(e) => groupMenu(e, g)}>
              {g.title}
              {#if g.kind === 'cloud'}
                <button class="link" aria-current={page === 'add' ? 'page' : undefined} onclick={() => (page = 'add')}>Add account</button>
              {/if}
            </h2>
            <div class="list">
              {#each g.list as p (p.key)}
                <div
                  data-key={p.key}
                  class={{ dragged: dragging() === p.key }}
                  animate:flip={{ duration: still ? 0 : 150 }}
                  {@attach sortable()}
                >
                  {@render entry(p, p.total && level(p, status.settings), g.list)}
                </div>
              {/each}
            </div>
          </section>
        {/each}
      </div>
      {#if status.update}
        <button class="entry" aria-current={page === 'settings' ? 'page' : undefined} onclick={() => (page = 'settings')}>
          <Icon name="download" /><span class="grow">New version: {status.update}</span>
        </button>
      {/if}
      <button class="entry" aria-current={page === 'clean' ? 'page' : undefined} onclick={clean}>
        <Icon name="broom" /><span class="grow">Free up space</span>
        {#if cleanBusy}<span class="note">Working</span>{/if}
      </button>
      <button class="entry" aria-pressed={chatting} onclick={() => (chatting ? (chatting = false) : ask())}>
        <Icon name="chat" /><span class="grow">Ask Claude</span>
      </button>
      <button class="entry" aria-current={page === 'settings' ? 'page' : undefined} onclick={() => (page = 'settings')}>
        <Icon name="settings" /><span class="grow">Settings</span>
      </button>
    </nav>
    <main>
      {#if error}<p class="error top" role="alert">{error}</p>{/if}
      {#if page === 'settings'}
        <Settings {status} changed={refresh} />
      {:else if page === 'add'}
        <Connect services={clouds} {changed} start={service} />
      {:else if page === 'place' && place}
        {#key place.key}
          {#if place.kind === 'cloud' && (!place.connected || (place.error && !place.total && !place.endless))}
            <Connect cloud={place} services={clouds} {changed} check={() => check(place)} checking={checking[place.key] === 'busy'} left={(id) => ((service = id), (page = 'add'))} />
          {:else}
            <Place {place} check={() => check(place)} checking={checking[place.key] === 'busy'} settings={status.settings} {clean} {ask} bind:full target={target?.key === place.key ? target : null} {picked} {opened} />
          {/if}
        {/key}
      {/if}
      {#if page === 'saved' && list}
        <div class="saved">{#key list.key}<Explorer disk={list} {ask} {picked} {opened} />{/key}</div>
      {/if}
      {#if cleaning}
        <div class="whole" hidden={page !== 'clean'}>
          {#key cleaning.key}<Clean place={cleaning} {ask} bind:busy={cleanBusy} />{/key}
        </div>
      {/if}
    </main>
    {#if topic}
      <aside hidden={!chatting} aria-label="Conversation with Claude"><Chat {topic} close={() => (chatting = false)} /></aside>
    {/if}
  </div>
{:else if error}
  <p class="error top" role="alert">{error}</p>
{/if}

<style>
  .shell { --side-width: clamp(190px, 23vw, 250px); display: grid; grid-template: minmax(0, 1fr) / var(--side-width) minmax(0, 1fr); height: 100%; overflow: hidden; }
  .chatting { grid-template-columns: var(--side-width) minmax(0, 1fr) 340px; }
  .wide { grid-template-columns: 0 minmax(0, 1fr); }
  .wide.chatting { grid-template-columns: 0 minmax(0, 1fr) 340px; }
  .wide nav { visibility: hidden; padding: 0; border: 0; }
  aside { border-inline-start: 1px solid var(--line); min-height: 0; overflow: hidden; background: var(--bg); }
  .shell { position: relative; }
  @media (max-width: 980px) {
    .chatting { grid-template-columns: var(--side-width) minmax(0, 1fr); }
    .wide.chatting { grid-template-columns: 0 minmax(0, 1fr); }
    aside { position: absolute; z-index: 5; inset-block: 0; inset-inline-end: 0; width: min(360px, 90vw); box-shadow: -6px 0 20px rgb(0 0 0 / 0.2); }
  }
  nav { background: var(--side); border-inline-end: 1px solid var(--line); padding: 14px 10px; display: flex; flex-direction: column; gap: 2px; overflow: hidden; }
  /* Only the places move when there are many; the buttons below stay in sight. */
  .places { flex: 1; min-height: 60px; overflow: hidden auto; align-content: start; }
  @media (max-height: 720px) {
    nav { padding-block: 6px; }
    nav h2 { padding-block: 6px 2px; }
    .entry { padding-block: 5px; }
    .bar { margin-block: 3px 1px; }
  }
  nav h2 { font-size: 13px; font-weight: 600; color: var(--muted); padding: 10px 10px 4px; }
  .entry { width: 100%; display: flex; gap: 10px; align-items: flex-start; padding: 8px 10px; background: none; border: 0; border-radius: 6px; text-align: start; }
  .entry:hover { background: var(--hover); }
  .entry[aria-current], .entry[aria-pressed='true'] { background: var(--track); }
  .grow { display: block; }
  .name { display: block; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-weight: 600; }
  .account { display: block; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: 12.5px; color: var(--muted); }
  :global([dir='rtl']) .account { direction: ltr; text-align: right; }
  nav h2 { display: flex; justify-content: space-between; gap: 10px; cursor: grab; }
  nav { position: relative; user-select: none; }
  .list { display: grid; grid-template-columns: minmax(0, 1fr); gap: 2px; }
  .dragged { position: relative; z-index: 1; border-radius: 6px; background: var(--raised); box-shadow: 0 3px 12px rgb(0 0 0 / 0.25); }
  .dragged, .dragged :global(*) { cursor: grabbing; }
  h2 .link { font-size: 13px; font-weight: 400; }
  .bar { display: block; height: 5px; margin: 5px 0 3px; border-radius: 3px; background: var(--line); overflow: hidden; }
  .bar span { display: block; height: 100%; background: var(--accent); border-start-end-radius: 3px; border-end-end-radius: 3px; }
  .bar .low { background: var(--low); }
  .bar .critical { background: var(--critical); }
  .note { display: flex; flex-wrap: wrap; justify-content: space-between; gap: 0 8px; font-size: 12.5px; color: var(--muted); }
  .checked :global(svg) { color: var(--ok); }
  .busy { animation: checking 0.9s ease-in-out infinite alternate; }
  @keyframes checking { to { opacity: 0.3; } }
  @media (prefers-reduced-motion: reduce) { .busy { animation: none; opacity: 0.5; } }
  .state { display: inline-flex; align-items: center; gap: 4px; color: var(--fg); }
  .state :global(svg) { width: 14px; height: 14px; }
  .state.low :global(svg) { color: var(--low); }
  .state.critical :global(svg) { color: var(--critical); }
  main { display: grid; grid-template: minmax(0, 1fr) / minmax(0, 1fr); overflow: auto; min-width: 0; }
  main:has(> .top) { grid-template-rows: auto minmax(0, 1fr); }
  .whole { height: 100%; min-height: 0; }
  .top { padding: 14px 24px 0; }
  .saved { height: 100%; min-height: 0; padding: 14px 18px; }
</style>
