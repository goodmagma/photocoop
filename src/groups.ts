/** The order of the files in the grid, and the titles between them. */
import type { Item, Place } from "./api";
import { dayTitle, monthTitle, wallClock } from "./format";
import { t } from "./i18n";

/** A year, a month or a day: the files from `from` up to `to`, excluded. */
export interface Group {
  key: string;
  year: string;
  title: string;
  from: number;
  to: number;
}

/** In a month of the places view: the files taken in a town on days in a row. */
export interface Block {
  group: number;
  from: number;
  to: number;
  /** `none`: no place was saved in the files. `unread`: it is not known yet. */
  kind: "town" | "none" | "unread";
  /** Where the newest file of a town was taken. */
  place: Place | null;
  /** The days of the files of a town; null for files without a date. */
  first: Date | null;
  last: Date | null;
}

export interface Arranged {
  list: Item[];
  groups: Group[];
  /** Only in the places view. */
  blocks: Block[];
}

const dateOf = (item: Item) => (item.taken === null ? null : wallClock(item.taken));
const dayKey = (d: Date | null) => d?.toISOString().slice(0, 10) ?? "";
/** The day a file was taken, "2026-12-30"; empty without a date. */
export const dayOf = (item: Item) => dayKey(dateOf(item));
export const yearOf = (item: Item) => dayOf(item).slice(0, 4);

/** The groups of files sorted by date, newest first. */
export function groupsOf(list: Item[], by: "years" | "months" | "days"): Group[] {
  const groups: Group[] = [];
  for (let i = 0; i < list.length; i++) {
    const d = dateOf(list[i]);
    const year = d ? String(d.getUTCFullYear()) : "";
    const key = !d ? "none" : by === "days" ? dayKey(d) : by === "months" ? d.toISOString().slice(0, 7) : year;
    const last = groups[groups.length - 1];
    if (last && last.key === key) {
      last.to = i + 1;
    } else {
      const title = !d ? t("grid.noDate") : by === "days" ? dayTitle(d) : by === "months" ? monthTitle(d) : year;
      groups.push({ key, year, title, from: i, to: i + 1 });
    }
  }
  return groups;
}

/** The same key for files of the same town; far from any town, for files a few kilometres apart. */
const townKey = ({ town, lat, lon }: Place) =>
  town ? `${town.country}/${town.province}/${town.name}` : `${lat.toFixed(1)}/${lon.toFixed(1)}`;

/**
 * The months, and in each month the files of every town together, newest first; days in a row in
 * the same town make one block. Files without a place close the month.
 */
export function byPlace(sorted: Item[], places: Map<number, Place>, unread: Set<number>): Arranged {
  const groups = groupsOf(sorted, "months");
  const list: Item[] = [];
  const blocks: Block[] = [];
  groups.forEach((g, group) => {
    const days = new Map<string, Map<string, { place: Place; items: Item[] }>>();
    const none: Item[] = [];
    const waiting: Item[] = [];
    for (const item of sorted.slice(g.from, g.to)) {
      const place = places.get(item.id);
      if (!place) {
        (unread.has(item.id) ? waiting : none).push(item);
        continue;
      }
      const day = dayOf(item);
      const towns = days.get(day) ?? new Map<string, { place: Place; items: Item[] }>();
      days.set(day, towns);
      const key = townKey(place);
      const town = towns.get(key);
      if (town) town.items.push(item);
      else towns.set(key, { place, items: [item] });
    }
    const add = (items: Item[], block: Pick<Block, "kind" | "place" | "first" | "last">) => {
      blocks.push({ ...block, group, from: list.length, to: list.length + items.length });
      for (const item of items) list.push(item);
    };
    let before = "";
    for (const towns of days.values()) {
      for (const [key, { place, items }] of towns) {
        const day = dateOf(items[0]);
        if (key === before) {
          const block = blocks[blocks.length - 1];
          for (const item of items) list.push(item);
          block.to = list.length;
          block.first = day;
        } else {
          add(items, { kind: "town", place, first: day, last: day });
        }
        before = key;
      }
    }
    if (none.length) add(none, { kind: "none", place: null, first: null, last: null });
    if (waiting.length) add(waiting, { kind: "unread", place: null, first: null, last: null });
  });
  return { list, groups, blocks };
}
