<script>
  import { onMount, tick, untrack } from 'svelte';
  import { invoke } from '@tauri-apps/api/core';
  import { listen } from '@tauri-apps/api/event';
  import Icon from './Icon.svelte';
  import { ask, size } from './format.js';
  import { tm } from './i18n.js';
  import { copy, menu } from './menu.js';
  import { fullPath, happened } from './proposal.js';

  let { topic, close } = $props();

  // { mine, text, error }, and when Claude proposes to delete something also { place, offers, stage, result }.
  let messages = $state([]);
  let text = $state('');
  let busy = $state(false);
  let looking = $state('');
  let list = $state();
  let turn = 0;

  const about = $derived(topic.place ? [topic.place.name + (topic.place.account ? ` (${topic.place.account})` : ''), ...topic.below].join(' › ') : '');

  async function down() {
    await tick();
    list?.scrollTo({ top: list.scrollHeight });
  }

  async function send(question) {
    question = question.trim();
    if (!question || !topic.place) return;
    const mine = ++turn;
    messages.push({ mine: true, text: question });
    busy = true;
    looking = '';
    down();
    let answer;
    try {
      const { place } = topic;
      const talk = messages.filter((m) => !m.error).map((m) => ({ mine: !!m.mine, text: m.text + happened(m) }));
      const { text, offers } = await invoke('chat', { disk: ask(place), below: topic.below, messages: talk });
      answer = { text, place, stage: 'open', offers: offers.map((o) => ({ ...o, keep: false })) };
    } catch (e) {
      answer = { text: tm(e), error: true };
    }
    // A newer question took over.
    if (mine !== turn) return;
    messages.push(answer);
    busy = false;
    down();
  }

  const path = (m, o) => fullPath(m.place, o.path);
  const going = (m) => m.offers.filter((o) => !o.keep);

  /** Only after a click on the button below the list. */
  async function approve(m) {
    const items = going(m).map((o) => $state.snapshot(o.path));
    if (m.stage !== 'open' || !items.length) return;
    m.stage = 'busy';
    try {
      const { done, failed } = await invoke('remove', { disk: ask(m.place), items, forever: false });
      const good = m.place.kind === 'cloud' ? `Deleted: ${done}.` : `Moved to the recycle bin: ${done}. Empty it to get the space back.`;
      const bad = `Not done: ${failed.map(([name, why]) => `${name} (${tm(why)})`).join(', ')}`;
      m.result = [done && good, failed.length && bad].filter(Boolean).join(' ');
    } catch (e) {
      m.result = tm(e);
    }
    m.stage = 'done';
    dispatchEvent(new CustomEvent('removed', { detail: m.place.key }));
    down();
  }

  function stop() {
    turn++;
    busy = false;
    invoke('cancel_chat');
  }

  /** What is selected, or else the whole message. */
  function messageMenu(event, m) {
    const text = getSelection().toString() || m.text;
    menu(event, [['Copy', () => copy(text)]]);
  }

  function submit(event) {
    event?.preventDefault();
    if (busy) return;
    const question = text;
    text = '';
    send(question);
  }

  function key(event) {
    if (event.key === 'Enter' && !event.shiftKey && !event.isComposing) submit(event);
  }

  $effect(() => {
    const question = topic.question;
    if (question) untrack(() => send(question));
  });

  onMount(() => {
    const stopListening = listen('looking', (e) => (looking = e.payload));
    return () => stopListening.then((f) => f());
  });
</script>

<div class="chat">
  <header>
    <h2>Ask Claude</h2>
    {#if messages.length}<button class="link" onclick={() => (stop(), (messages = []))}>New conversation</button>{/if}
    <button class="icon" aria-label="Close" onclick={close}><Icon name="close" /></button>
  </header>
  <p class="muted about" title={about}>About {about}</p>

  <div class="list" bind:this={list} role="log">
    {#if !messages.length}
      <p>Ask why a file or folder exists, which program made it, or whether it can go.</p>
      <p class="muted">Claude sees names, sizes and dates, which go to Anthropic. It cannot open files. It can propose what to delete, but only you can have that done. Each question counts towards your Claude usage.</p>
      {#each ['What stands out here?', 'What are the oldest large files?', 'Propose what I can delete here'] as example (example)}
        <button class="button" onclick={() => send(example)}>{example}</button>
      {/each}
    {/if}
    {#each messages as m, i (i)}
      <!-- svelte-ignore a11y_no_static_element_interactions -->
      <div class={['message', { mine: m.mine, error: m.error }]} oncontextmenu={(e) => messageMenu(e, m)}>{m.text}</div>
      {#if m.offers?.length}
        <section class="offers" aria-label="Proposal to delete">
          <ul>
            {#each m.offers as o (o.path.join('/'))}
              <li>
                <label>
                  <input type="checkbox" disabled={m.stage !== 'open'} bind:checked={() => !o.keep, (on) => (o.keep = !on)} />
                  <span class="what" dir="ltr">{path(m, o)}</span>
                  <span class="muted">{size(o.size)}</span>
                </label>
                {#if o.synced}<div class="warning">Synced folder: this also disappears from your other devices.</div>{/if}
                {#if o.shared}<div class="warning">Shared: other people lose this too.</div>{/if}
              </li>
            {/each}
          </ul>
          {#if m.stage === 'open'}
            {#if m.place.storage}<p class="warning">You cannot get this back.</p>{/if}
            <p class="muted">Nothing happens until you agree.</p>
            <div class="row">
              <button class="button" onclick={() => (m.stage = 'declined')}>No</button>
              <button class="button primary" disabled={!going(m).length} onclick={() => approve(m)}>
                {[m.place.kind === 'cloud' ? `Delete from ${m.place.name}` : 'Move to recycle bin', going(m).length && `(${size(going(m).reduce((all, o) => all + o.size, 0))})`].filter(Boolean).join(' ')}
              </button>
            </div>
          {:else if m.stage === 'busy'}<p role="status">{m.place.kind === 'cloud' ? `Deleting from ${m.place.name}.` : 'Moving to the recycle bin.'}</p>
          {:else if m.stage === 'declined'}<p class="muted">Nothing was deleted.</p>
          {:else}<p role="status">{m.result}</p>{/if}
        </section>
      {/if}
    {/each}
    {#if busy}
      <div class="muted" role="status">
        {looking ? `Looking in ${looking}` : 'Thinking'}
        <button class="link" onclick={stop}>Stop</button>
      </div>
    {/if}
  </div>

  <form onsubmit={submit}>
    <textarea rows="2" aria-label="Your question" placeholder="Your question" bind:value={text} onkeydown={key}></textarea>
    <button class="button primary" disabled={busy || !text.trim()}>Send</button>
  </form>
</div>

<style>
  .chat { height: 100%; display: flex; flex-direction: column; }
  header { display: flex; align-items: center; gap: 12px; padding: 14px 10px 0 16px; }
  h2 { flex: 1; }
  .about { padding: 0 16px 10px; font-size: 12.5px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; border-bottom: 1px solid var(--line); }
  .list { flex: 1; min-height: 0; overflow: auto; padding: 16px; display: flex; flex-direction: column; align-items: flex-start; gap: 12px; }
  .message { white-space: pre-wrap; overflow-wrap: anywhere; user-select: text; }
  .offers { align-self: stretch; display: grid; gap: 8px; padding: 10px 12px; border: 1px solid var(--line); border-radius: 8px; }
  .offers ul { list-style: none; margin: 0; padding: 0; display: grid; gap: 8px; max-height: 260px; overflow: auto; }
  .offers label { display: grid; grid-template-columns: auto minmax(0, 1fr) auto; gap: 8px; align-items: start; }
  .offers input { margin-top: 3px; }
  .what { overflow-wrap: anywhere; unicode-bidi: isolate; text-align: start; }
  .offers .row { justify-content: flex-end; }
  .warning { color: var(--low); font-size: 12.5px; }
  .mine { align-self: flex-end; max-width: 90%; padding: 8px 12px; border-radius: 8px; background: var(--track); }
  form { display: grid; gap: 8px; justify-items: end; padding: 12px 16px 16px; border-top: 1px solid var(--line); }
  textarea { width: 100%; resize: none; field-sizing: content; max-height: 140px; }
</style>
