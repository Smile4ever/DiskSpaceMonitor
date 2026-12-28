import { windows } from './format.js';

/** The full path of something that Claude proposes to delete. */
export function fullPath(place, below) {
  if (place.kind === 'cloud') return `/${below.join('/')}`;
  const between = windows ? '\\' : '/';
  return place.id.replace(/[\\/]*$/, between) + below.join(between);
}

/** For Claude, so not translated: what became of the things that it proposed to delete. */
export function happened({ place, offers, stage, result }) {
  if (!offers?.length) return '';
  const names = offers.map((o) => fullPath(place, o.path)).join('; ');
  const end = { done: `The user approved${offers.some((o) => o.keep) ? ' a part' : ''}. Result: ${result}`, declined: 'The user said no.' };
  return `\n[You proposed to delete: ${names}. ${end[stage] ?? 'The user has not approved this yet.'}]`;
}
