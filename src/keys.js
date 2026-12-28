/** What a key does in a list; the names of the keys are no visible text. */
const moves = {
  ArrowUp: (at) => at - 1,
  ArrowDown: (at) => at + 1,
  PageUp: (at, page) => at - page,
  PageDown: (at, page) => at + page,
  Home: () => 0,
  End: () => Infinity,
};
const others = { ArrowRight: 'open', ArrowLeft: 'close', Enter: 'start', Delete: 'remove', F5: 'refresh' };

export function pressed(event, at, page) {
  if (event.altKey) return null;
  const move = moves[event.key];
  if (move) return { to: move(at, page) };
  if (event.ctrlKey || event.metaKey) {
    const letter = event.key.toLowerCase();
    return letter === 'a' ? { what: 'all' } : letter === 'c' ? { what: 'copy' } : null;
  }
  if (others[event.key]) return { what: others[event.key] };
  return event.key.length === 1 && event.key !== ' ' ? { letter: event.key } : null;
}
