/**
 * UI translations. The language is resolved by the backend (`get_language` in
 * src-tauri/src/lib.rs) from the settings, or from the system locale, and loaded once before
 * the first render (see main.tsx).
 *
 * `{name}` placeholders are filled from the `params` of `t`.
 */
import { invoke } from "@tauri-apps/api/core";
import { it, type Key } from "./locales/it";
import { en } from "./locales/en";

export type { Key };

/** Mirrors `get_language` in src-tauri/src/lib.rs. */
export type Lang = "it" | "en";

const DICTIONARIES: Record<Lang, Record<Key, string>> = { it, en };
let current: Lang = "it";

/** The language the window renders in. */
export const language = () => current;

/** Loads the resolved language; call before the first render. */
export async function initI18n(): Promise<void> {
  try {
    current = await invoke<Lang>("get_language");
  } catch {
    current = "it";
  }
  document.documentElement.lang = current;
}

export function t(key: Key, params?: Record<string, string | number>): string {
  const text = DICTIONARIES[current][key] ?? it[key];
  return params ? text.replace(/\{(\w+)\}/g, (m, name) => (name in params ? String(params[name]) : m)) : text;
}

type PluralBase<K> = K extends `${infer B}.one` ? B : never;

/** A plural text: `{base}.one` for 1, `{base}.other` otherwise; `{n}` is the formatted count. */
export function tn(base: PluralBase<Key>, n: number, params?: Record<string, string | number>): string {
  return t(`${base}.${n === 1 ? "one" : "other"}` as Key, { n: num(n), ...params });
}

/** A number in the current language: 1.234 in Italian. */
export function num(n: number): string {
  return new Intl.NumberFormat(current).format(n);
}
