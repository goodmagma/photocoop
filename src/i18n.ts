/**
 * UI translations. The language is resolved by the backend (`get_language` in
 * src-tauri/src/lib.rs) from the settings, or from the system locale, and loaded once before
 * the first render (see main.tsx).
 *
 * `{name}` placeholders are filled from the `params` of `t`.
 */
import { invoke } from "@tauri-apps/api/core";
import { it, type Key } from "./locales/it";
import { de } from "./locales/de";
import { en } from "./locales/en";
import { es } from "./locales/es";
import { fr } from "./locales/fr";
import { pt } from "./locales/pt";

export type { Key };

/** Mirrors `LANGUAGES` in src-tauri/src/lib.rs. */
export type Lang = "de" | "en" | "es" | "fr" | "it" | "pt";

const DICTIONARIES: Record<Lang, Record<Key, string>> = { de, en, es, fr, it, pt };
let current: Lang = "it";
let plurals = new Intl.PluralRules(current);

/** The language the window renders in. */
export const language = () => current;

/** Loads the resolved language; call before the first render. */
export async function initI18n(): Promise<void> {
  try {
    current = await invoke<Lang>("get_language");
  } catch {
    current = "it";
  }
  if (!(current in DICTIONARIES)) current = "en";
  plurals = new Intl.PluralRules(current);
  document.documentElement.lang = current;
}

export function t(key: Key, params?: Record<string, string | number>): string {
  const text = DICTIONARIES[current][key] ?? it[key];
  return params ? text.replace(/\{(\w+)\}/g, (m, name) => (name in params ? String(params[name]) : m)) : text;
}

type PluralBase<K> = K extends `${infer B}.one` ? B : never;

/** A plural text: `{base}.one` where the language uses the singular (1; also 0 in French and
 * Portuguese), `{base}.other` otherwise; `{n}` is the formatted count. */
export function tn(base: PluralBase<Key>, n: number, params?: Record<string, string | number>): string {
  return t(`${base}.${plurals.select(n) === "one" ? "one" : "other"}` as Key, { n: num(n), ...params });
}

/** A number in the current language: 1.234 in Italian. */
export function num(n: number): string {
  return new Intl.NumberFormat(current).format(n);
}
