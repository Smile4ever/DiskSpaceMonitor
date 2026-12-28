import { invoke } from '@tauri-apps/api/core';
import { LogicalPosition } from '@tauri-apps/api/dpi';
import { Menu } from '@tauri-apps/api/menu';
import { ask, inFiles } from './format.js';

/** Between two groups of items. */
export const line = 'line';
let last = null;

/** Shows a menu of the system at the pointer, or at the focus when it was asked with the keyboard.
 * An item is [text, action, enabled, checked], with a list instead of the action for a menu of its own;
 * what does not apply can be false. */
export async function menu(event, items) {
  event.preventDefault();
  const place = new LogicalPosition(event.clientX, event.clientY);
  // Only now: a chosen item of the last menu may still have had to arrive.
  last?.close().catch(() => {});
  last = await Menu.new({ items: entries(items) });
  await last.popup(place);
}

function entries(items) {
  const list = items.filter(Boolean).filter((item, i, all) => item !== line || (i > 0 && i < all.length - 1 && all[i - 1] !== line));
  return list.map((item) => {
    if (item === line) return { item: 'Separator' };
    const [text, action, enabled = true, checked] = item;
    if (Array.isArray(action)) return { text, enabled, items: entries(action) };
    return { text, enabled, action: () => action(), ...(checked !== undefined && { checked }) };
  });
}

/** The item that shows this in the file manager; false for something that is only in the cloud. */
export async function filesItem(event, place, below, fail) {
  // Before the waiting: after it the menu of the browser is there already.
  event.preventDefault();
  const cloud = place.kind === 'cloud';
  const args = { disk: ask(place), below };
  if (cloud && !(await invoke('has_local', args).catch(() => false))) return false;
  return [inFiles, () => invoke(cloud ? 'reveal_local' : 'reveal_folder', args).catch(fail)];
}

/** Opens a file with its own program; one that is only in the cloud with `otherwise`. */
export async function openFile(place, below, otherwise) {
  const args = { disk: ask(place), below };
  if (place.kind === 'cloud' && !(await invoke('has_local', args))) return otherwise();
  return invoke('open_file', args);
}

/** The menu of the browser itself is only of use for text: to copy and paste. */
export function noBrowserMenu(event) {
  const selection = getSelection();
  const text = event.target.closest?.('input, textarea') || (!selection.isCollapsed && selection.containsNode(event.target, true));
  if (!text) event.preventDefault();
}

export const copy = (text) => invoke('copy', { text });
