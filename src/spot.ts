/** Where the user is in the grid, told by a photo and not by pixels, so that it holds in another list. */
import type { Item } from "./api";
import { dayOf, type Group } from "./groups";

export interface Spot {
  item: Item;
  /** The title of its group is at the top, not the photo. */
  head: boolean;
  /** How far below the top the photo is, in pixels. */
  offset: number;
}

/**
 * The place nearest to `spot` in another list, when the filters or the grouping change: the same
 * photo, or the same day or month. When nothing is left of it, what comes next in the same year,
 * then what comes before in it; only then another year. `item` is null for the title of the group.
 */
export function findSpot(spot: Spot, list: Item[], groups: Group[]): { group: number; item: number | null } {
  if (!spot.head) {
    const item = list.findIndex((i) => i.id === spot.item.id);
    if (item >= 0) return { group: groups.findIndex((g) => item < g.to), item };
  }
  const taken = spot.item.taken;
  const day = dayOf(spot.item) || "none";
  const same = groups.findIndex((g) => day.startsWith(g.key));
  if (same >= 0) {
    if (spot.head || taken === null) return { group: same, item: null };
    const { from, to } = groups[same];
    const next = list.slice(from, to).findIndex((i) => i.taken !== null && i.taken <= taken);
    return { group: same, item: next < 0 ? to - 1 : from + next };
  }
  // From the newest to the oldest; the files without a date close the list.
  const last = groups.length - 1;
  const after = day === "none" ? -1 : groups.findIndex((g) => g.key === "none" || g.key < day);
  const before = after < 0 ? last : after - 1;
  const inYear = (g: number) => g >= 0 && groups[g].year === day.slice(0, 4);
  return { group: after >= 0 && (inYear(after) || !inYear(before)) ? after : Math.max(0, before), item: null };
}
