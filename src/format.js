import { LOCALE, ltr, t } from './i18n.js';

export const number = (n, digits = 0) =>
  n.toLocaleString(LOCALE, { maximumFractionDigits: digits });

const percents = new Intl.NumberFormat(LOCALE, { minimumFractionDigits: 1, maximumFractionDigits: 1 });
/** A part of 1 as a number of percent, always with one decimal, so that they line up. */
export const percent = (part) => percents.format(100 * part);

/** A size in GB, as short as it can be read. */
export const size = (gb) => ltr(short(gb));

function short(gb) {
  if (gb >= 1000) return `${number(gb / 1024, 1)} TB`;
  if (gb >= 100) return `${number(gb, 0)} GB`;
  if (gb >= 0.95) return `${number(gb, 1)} GB`;
  const mb = gb * 1024;
  if (mb >= 10) return `${number(mb, 0)} MB`;
  if (mb >= 0.95) return `${number(mb, 1)} MB`;
  return `${number(Math.ceil(mb * 1024), 0)} KB`;
}

export const windows = navigator.userAgent.includes('Windows');
/** In the words of the system. */
export const inFiles = windows ? t('Open in File Explorer') : t('Show in file manager');

const dates = new Intl.DateTimeFormat(LOCALE, { day: 'numeric', month: 'short', year: 'numeric' });
export const date = (seconds) => (seconds ? dates.format(seconds * 1000) : '');

/** The attributes of Windows, as letters: read-only, hidden, system, archive, sparse, compressed, encrypted, only online, and with more names. */
const letters = [['R', 0x1], ['H', 0x2], ['S', 0x4], ['A', 0x20], ['P', 0x200], ['C', 0x800], ['E', 0x4000], ['O', 0x441000], ['L', 0x40000000]];
export const attributes = (bits) => letters.filter(([, bit]) => bits & bit).map(([letter]) => letter).join('');

const times = new Intl.DateTimeFormat(LOCALE, { hour: '2-digit', minute: '2-digit', second: '2-digit' });
export const time = (milliseconds) => times.format(milliseconds);
const exact = new Intl.DateTimeFormat(LOCALE, { dateStyle: 'short', timeStyle: 'medium' });
/** The same as `date`, to the second. */
export const second = (seconds) => (seconds ? exact.format(seconds * 1000) : '');
/** A size in GB, in bytes. */
export const bytes = (gb) => number(Math.round(gb * 1024 ** 3));
const moments = new Intl.DateTimeFormat(LOCALE, { dateStyle: 'medium', timeStyle: 'short' });
export const moment = (seconds) => (seconds ? moments.format(seconds * 1000) : '');

/** How the commands call a disk or an account. */
export const ask = (place) => (place.kind === 'cloud' ? place.key : place.id);

export const levels = {
  ok: { icon: 'check', text: t('Enough room') },
  low: { icon: 'alert', text: t('Running low') },
  critical: { icon: 'alert', text: t('Almost full') },
};

/** Only the disks inside the computer have a limit in GB, the rest in percent; urgent is a third of it, as in cloud.rs. */
export function limits(place, settings) {
  const warn = (place.total * settings.cloud) / 100;
  return place.kind === 'fixed' ? [settings.warn, settings.critical] : [warn, warn / 3];
}

export function level(place, settings) {
  if (!place.total) return 'ok';
  const [warn, critical] = limits(place, settings);
  return place.free < critical ? 'critical' : place.free < warn ? 'low' : 'ok';
}

const day = 24 * 3600_000;

/** Follows the trend of the past two weeks. Null when there is too little to go on. */
export function forecast(points, free) {
  const end = points.at(-1)?.time ?? 0;
  const recent = points.filter((p) => p.time > end - 14 * day);
  if (recent.length < 10 || end - recent[0].time < 3 * day) return null;
  const x = recent.map((p) => (p.time - end) / day);
  const mx = x.reduce((a, b) => a + b, 0) / x.length;
  const my = recent.reduce((a, p) => a + p.free, 0) / x.length;
  const slope =
    recent.reduce((a, p, i) => a + (x[i] - mx) * (p.free - my), 0) / x.reduce((a, b) => a + (b - mx) ** 2, 0);
  const days = slope < 0 ? free / -slope : Infinity;
  if (days > 365) return t('Not filling up at this pace');
  const [n, unit] = days < 14 ? [Math.max(1, days), 'day'] : days < 60 ? [days / 7, 'week'] : [days / 30, 'month'];
  return t('Full at this pace: {0}', new Intl.RelativeTimeFormat(LOCALE).format(Math.round(n), unit));
}

/** What the map looks like before somebody changes it: the colours are those of map.rs. */
export const usualLook = {
  brightness: 1, height: 1, flatter: 0.78, x: -1, y: -1, grid: false, gridColour: '#202020', mark: '#ffffff',
  colours: ['#5a6eff', '#ff4646', '#28c83c', '#e1c81e', '#1ec8d2', '#eb50e1', '#ff9128', '#8cc828', '#a064ff', '#28a5ff', '#ff5a96', '#1ebe8c', '#be915a', '#828cbe', '#969696'],
};
const rgb = (hex) => [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16));
/** The same, as the core wants it. */
export const forCore = (look) => ({ ...look, grid: look.grid ? rgb(look.gridColour) : null, colours: look.colours.map(rgb) });

/** Of patterns to leave something out. */
export const folders = windows ? 'node_modules\nC:\\Backup*' : 'node_modules\n/data/backup*';
export const patterns = '*.tmp\n~*';

/** Of a command of the user. */
export const example = '"C:\\Program Files\\7-Zip\\7zFM.exe" %p';
