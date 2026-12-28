import { invoke } from '@tauri-apps/api/core';
// The same languages as in src-tauri/src/language.rs. The English text is the key.
export const LANGUAGES = [['en', 'English'], ['nl', 'Nederlands'], ['de', 'Deutsch'], ['zh', '中文'], ['hi', 'हिन्दी'], ['es', 'Español'], ['ar', 'العربية'], ['fr', 'Français'], ['bn', 'বাংলা'], ['pt', 'Português'], ['id', 'Bahasa Indonesia'], ['ur', 'اردو'], ['ru', 'Русский'], ['ja', '日本語'], ['it', 'Italiano'], ['sv', 'Svenska'], ['pl', 'Polski'], ['uk', 'Українська'], ['vi', 'Tiếng Việt'], ['fa', 'فارسی']];
const LOCALES = { en: 'en-GB', nl: 'nl-BE', de: 'de-DE', zh: 'zh-CN', hi: 'hi-IN', es: 'es-ES', ar: 'ar', fr: 'fr-FR', bn: 'bn-BD', pt: 'pt-PT', id: 'id-ID', ur: 'ur-PK', ru: 'ru-RU', ja: 'ja-JP', it: 'it-IT', sv: 'sv-SE', pl: 'pl-PL', uk: 'uk-UA', vi: 'vi-VN', fa: 'fa-IR' };
// Only the chosen language is loaded.
const FILES = import.meta.glob('./languages/*.json', { import: 'default' });
export let LOCALE = 'en-GB';
let words = {};
let patterns = [];

const fill = (s, a) => s.replace(/\{(\d+)\}/g, (_, i) => a[i] ?? '');
/** Translates a text of the screens. Without a translation it stays English. */
export const t = (k, ...a) => fill(words[k] || k, a);
/** Keeps a name, address or size from left to right in a language that runs the other way. */
export const ltr = (s) => (s && document.documentElement.dir === 'rtl' ? `\u2066${s}\u2069` : s);
/** Translates a message from the core, which arrives with its values filled in: as a whole, or else per sentence. */
export function tm(message, depth = 0) {
  const s = String(message);
  if (depth > 3) return s;
  if (words[s]) return words[s];
  for (const [pattern, k] of patterns) {
    const m = pattern.exec(s);
    if (m) return fill(words[k], m.slice(1).map((x) => tm(x, depth + 1)));
  }
  // Per sentence, and only then per part: a sentence can have a colon in it.
  for (const end of [/(?<=[.!?]) (?=\S)/, /(?<=:) (?=\S)/]) {
    const parts = s.split(end);
    if (parts.length > 1) return parts.map((x) => tm(x, depth + 1)).join(' ');
  }
  return s;
}

/** The core knows the language, because the tray icon needs it before there is a window. */
export async function loadLanguage() {
  const language = await invoke('language').catch(() => 'en');
  LOCALE = LOCALES[language] ?? 'en-GB';
  document.documentElement.lang = language;
  document.documentElement.dir = ['ar', 'ur', 'fa'].includes(language) ? 'rtl' : 'ltr';
  if (language === 'en') return;
  words = await FILES[`./languages/${language}.json`]();
  // Longest fixed text first: the most specific pattern wins.
  const fixed = (k) => k.replace(/\{\d+\}/g, '');
  patterns = Object.keys(words)
    .filter((k) => k !== fixed(k) && /\p{L}{3}/u.test(fixed(k)))
    .sort((a, b) => fixed(b).length - fixed(a).length)
    .map((k) => [new RegExp(`^${k.split(/\{\d+\}/).map((x) => x.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')).join('([\\s\\S]*?)')}$`), k]);
}
