/** The order of the list on the left, as the user dragged it. Kept between sessions. */
const memory = 'order';

function load() {
  try {
    const saved = JSON.parse(localStorage.getItem(memory));
    return Array.isArray(saved) ? saved : [];
  } catch {
    return [];
  }
}

let order = $state.raw(load());
let dragged = $state(null);
let justDropped = false;

export const dragging = () => dragged;

/** Items in the chosen order; new ones come last, in the order they already had. */
export function sorted(items, key) {
  const place = (item) => {
    const i = order.indexOf(key(item));
    return i < 0 ? Infinity : i;
  };
  return items.toSorted((a, b) => {
    const [x, y] = [place(a), place(b)];
    return x === y ? 0 : x - y;
  });
}

function move(keys, from, to) {
  if (to < 0 || to >= keys.length || from === to) return;
  const result = keys.toSpliced(from, 1);
  result.splice(to, 0, keys[from]);
  // What is not plugged in now keeps its place among the others.
  order = [...order.filter((k) => !keys.includes(k)), ...result];
  localStorage.setItem(memory, JSON.stringify(order));
}

/** One place up (-1) or down (1). */
export function shift(keys, key, step) {
  const from = keys.indexOf(key);
  move(keys, from, from + step);
}

/** For an element with `data-key`, among its siblings; `handle` is what can be held. */
export function sortable(handle = null) {
  return (element) => {
    const siblings = () => [...element.parentElement.children].filter((e) => e.dataset.key);
    const keys = () => siblings().map((e) => e.dataset.key);
    const mine = (target) => (handle ? target.closest(handle)?.closest('[data-key]') === element : true);

    function down(event) {
      if (event.button !== 0 || !mine(event.target)) return;
      // A group holds entries that can be dragged themselves.
      event.stopPropagation();
      const start = event.clientY;
      const key = element.dataset.key;

      function moved(e) {
        if (e.pointerId !== event.pointerId) return;
        if (dragged !== key) {
          if (Math.abs(e.clientY - start) < 6) return;
          dragged = key;
        }
        const all = siblings();
        const from = all.indexOf(element);
        // Past the middle of another one: take its place.
        const middle = (el) => el.offsetTop - el.offsetParent.scrollTop + el.offsetParent.getBoundingClientRect().top + el.offsetHeight / 2;
        let to = from;
        while (to + 1 < all.length && e.clientY > middle(all[to + 1])) to++;
        while (to > 0 && e.clientY < middle(all[to - 1])) to--;
        move(keys(), from, to);
      }
      function end() {
        window.removeEventListener('pointermove', moved);
        window.removeEventListener('pointerup', end);
        window.removeEventListener('pointercancel', end);
        if (dragged === key) {
          dragged = null;
          // The click that follows is part of dragging.
          justDropped = true;
          setTimeout(() => (justDropped = false));
        }
      }
      window.addEventListener('pointermove', moved);
      window.addEventListener('pointerup', end);
      window.addEventListener('pointercancel', end);
    }
    function click(event) {
      if (!justDropped) return;
      event.preventDefault();
      event.stopPropagation();
    }
    function press(event) {
      const step = { ArrowUp: -1, ArrowDown: 1 }[event.key];
      if (!step || !event.altKey || !mine(event.target)) return;
      event.preventDefault();
      event.stopPropagation();
      const focus = document.activeElement;
      const from = keys().indexOf(element.dataset.key);
      move(keys(), from, from + step);
      // Moving an element in the page can take the focus away.
      requestAnimationFrame(() => focus.focus());
    }
    element.addEventListener('pointerdown', down);
    element.addEventListener('click', click, true);
    element.addEventListener('keydown', press);
    return () => {
      element.removeEventListener('pointerdown', down);
      element.removeEventListener('click', click, true);
      element.removeEventListener('keydown', press);
    };
  };
}
