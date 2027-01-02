/** Sizes, dates and durations in the current language. */
import type { Item, Place, Town } from "./api";
import { language, t, tn } from "./i18n";

export function bytes(b: number): string {
  const n = (v: number, digits: number) => v.toLocaleString(language(), { maximumFractionDigits: digits });
  // French counts in octets: Go, Mo, Ko.
  const B = language() === "fr" ? "o" : "B";
  if (b >= 1e12) return `${n(b / 1e12, 1)} T${B}`;
  if (b >= 1e9) return `${n(b / 1e9, 1)} G${B}`;
  if (b >= 1e6) return `${n(b / 1e6, 0)} M${B}`;
  if (b > 0) return `${n(Math.max(1, b / 1e3), 0)} K${B}`;
  return `0 M${B}`;
}

export const items = (n: number) => tn("items", n);

/** The bytes of some files together. */
export const sizeOf = (list: Item[]) => list.reduce((s, i) => s + i.size, 0);

/**
 * Capture times are local wall-clock times sent as seconds since 1970 "as if UTC": they are
 * read and formatted in UTC so that no time zone shifts them.
 */
export const wallClock = (seconds: number) => new Date(seconds * 1000);

const formatters = new Map<string, Intl.DateTimeFormat>();
function formatter(options: Intl.DateTimeFormatOptions): Intl.DateTimeFormat {
  const key = JSON.stringify(options);
  let f = formatters.get(key);
  if (!f) {
    f = new Intl.DateTimeFormat(language(), { ...options, timeZone: "UTC" });
    formatters.set(key, f);
  }
  return f;
}

const cap = (s: string) => s.charAt(0).toUpperCase() + s.slice(1);

export const monthTitle = (d: Date) => cap(formatter({ month: "long", year: "numeric" }).format(d));
/** The month inside a sentence: «agosto 2025». */
export const monthName = (d: Date) => formatter({ month: "long", year: "numeric" }).format(d);
/** «giugno – agosto 2025», or «dicembre 2024 – gennaio 2025». */
export function monthRange(first: Date, last: Date): string {
  const to = monthName(last);
  if (first.getUTCFullYear() !== last.getUTCFullYear()) return `${monthName(first)} – ${to}`;
  if (first.getUTCMonth() === last.getUTCMonth()) return to;
  return `${formatter({ month: "long" }).format(first)} – ${to}`;
}
export const dayTitle = (d: Date) =>
  cap(formatter({ weekday: "long", day: "numeric", month: "long", year: "numeric" }).format(d));
/** «sab 4 lug 2026», or «5–12 set 2026» for more days. */
export function dayRange(first: Date, last: Date): string {
  if (first.toISOString().slice(0, 10) === last.toISOString().slice(0, 10)) {
    return formatter({ weekday: "short", day: "numeric", month: "short", year: "numeric" }).format(first);
  }
  // Italian ranges come with a zero: «05–12 set 2026».
  const range = formatter({ day: "numeric", month: "short", year: "numeric" }).formatRange(first, last);
  return range.replace(/\b0(\d)\b/g, "$1");
}
export const longDate = (d: Date, withTime: boolean) =>
  cap(
    formatter(
      withTime
        ? { day: "numeric", month: "long", year: "numeric", hour: "2-digit", minute: "2-digit" }
        : { day: "numeric", month: "long", year: "numeric" },
    ).format(d),
  );

export function duration(ms: number): string {
  const s = Math.round(ms / 1000);
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const pad = (v: number) => String(v).padStart(2, "0");
  return h ? `${h}:${pad(m)}:${pad(s % 60)}` : `${m}:${pad(s % 60)}`;
}

export function eta(seconds: number): string {
  if (seconds < 50) return t("eta.lessMinute");
  const m = Math.round(seconds / 60);
  if (m <= 1) return t("eta.minute");
  if (m < 90) return t("eta.minutes", { n: m });
  return t("eta.hours", { n: (Math.round(m / 6) / 10).toLocaleString(language()) });
}

export function coordinates(lat: number, lon: number, digits = 4): string {
  const f = (v: number) => Math.abs(v).toLocaleString(language(), { maximumFractionDigits: digits });
  return `${f(lat)}° ${lat >= 0 ? "N" : "S"}, ${f(lon)}° ${lon >= 0 ? "E" : "W"}`;
}

let countries: Intl.DisplayNames | undefined;

/** «Siena SI» for an Italian, «Siena, Italy» for the others. */
export function townName({ name, province, country }: Town): string {
  if (province && language() === "it") return `${name} ${province}`;
  countries ??= new Intl.DisplayNames(language(), { type: "region" });
  const land = countries.of(country) ?? country;
  return land === name ? name : `${name}, ${land}`;
}

/** The town, or about where it is when there is none near. */
export const placeName = (p: Place) => (p.town ? townName(p.town) : coordinates(p.lat, p.lon, 1));
