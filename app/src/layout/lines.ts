// Inserting worksheet lines at the crosshair and the
// flow shifts of the page breaks and of Add/Remove Space.
//
// The content of the sheet is one strip: the printable areas of the pages one after the other,
// each page as long as its flow (down to its end, or to the bottom margin). Inserting or removing
// space moves everything after a point along the strip, so the distances between the regions never
// change and removing the space puts everything back. The pages are then cut from the strip again:
// a row that would reach past the bottom margin starts the next page, and the page before it ends
// there (an automatic end, stored with the author's breaks). An author's page break is a cut that
// moves with the content. A region outside the printable area is never moved by these commands.
// Pure, so the page arithmetic can be tested without a DOM.

import type { PageSetup } from "../equavelaApi";
import { AREA_HEADER_PT, MIN_AREA_PT } from "./areas";
import { GRID_PT, printableArea, snapToGrid } from "./geometry";

/**
 * Height of one inserted worksheet line, points: one line of the reference application's grid. The regions of the the reference application
 * worksheet sit at whole multiples of 14.17 pt (5 mm) and consecutive math lines touch at that pitch, so a line
 * is 15 pt on our 3 pt grid.
 */
export const WORKSHEET_LINE_PT = 15;

/**
 * A region as the line commands move it: its stored place in points (`page` 1-based), `h` its height
 * when it is known, `x` and `w` its horizontal extent when it is known.
 */
export type LineRegion = {
  id: string;
  page: number;
  y: number;
  h?: number;
  rise?: number;
  selectionY?: number;
  isArea?: boolean;
  x?: number;
  w?: number;
};

/** A new stored place of a region (page 1-based, y in points). */
export type FlowPlace = { id: string; page: number; y: number };

/** Where a page ends before its bottom margin: an author's break, or an automatic end (`auto`). */
export type PageEnd = { page: number; y: number; auto?: boolean };

export type FlowShift = {
  /** The new stored places of the regions that moved. */
  moves: FlowPlace[];
  /** Where the shift point itself ends up. */
  at: { page: number; y: number };
  /** Every page end of the sheet after the shift, the author's breaks and the automatic ends. */
  breaks: PageEnd[];
};

export type LineInsertion = {
  /** The new stored places of the regions that moved. */
  moves: FlowPlace[];
  /** Where the crosshair goes: one line below the inserted one, on the next page past an end. */
  crosshair: { page: number; y: number };
  /** Every page end of the sheet after the insertion. */
  breaks: PageEnd[];
};

/** An area band of the sheet: the page and the vertical span it covers. */
export type LineBand = { page: number; y: number; height: number };

/**
 * Where the line goes for a crosshair at `y` of `page`: the top of the area band the crosshair is
 * inside, else the crosshair itself. Inserting the line before the area moves the band and all its
 * members together, so a member is never pushed out of its area.
 */
export function lineInsertionPoint(bands: readonly LineBand[], page: number, y: number): { page: number; y: number } {
  const band = bands.find((b) => b.page === page && y >= b.y - EPS && y < b.y + b.height - EPS);
  return band ? { page: band.page, y: band.y } : { page, y };
}

const EPS = 1e-6;

/** The page setup the line commands read, with the page ends of the worksheet. */
export type FlowSetup = PageSetup & { breaks?: readonly PageEnd[] };

/**
 * The strip of the sheet: a region at `y` of `page` sits `startOf(page) + (y - origin)` points into
 * it, and a strip offset maps back to a page and a y. A page is `bottomOf(page) - origin` points of
 * strip: the printable height, or down to its end.
 */
function flowFrame(setup: FlowSetup, _view: "page" | "draft") {
  // Both views flow through the printable area: the margins are never filled by moving lines,
  // so what is moved past the bottom margin continues on the next page in the draft view too.
  const area = printableArea(setup);
  const origin = area.top;
  const stride = area.height;
  const ends = new Map<number, number>();
  for (const entry of setup.breaks ?? []) {
    ends.set(Math.round(entry.page), Math.min(area.bottom, Math.max(origin, entry.y)));
  }
  const lastEnd = Math.max(0, ...ends.keys());
  /** Where the strip of `page` ends: its end, else the bottom margin. */
  const bottomOf = (page: number) => ends.get(page) ?? area.bottom;
  /** The strip offset of the top of `page`: every page before it, each as long as its own strip. */
  const startOf = (page: number) => {
    let start = (page - 1) * stride;
    for (const [ended, end] of ends) if (ended < page) start -= area.bottom - end;
    return start;
  };
  /** The page a strip offset falls on; a page with no strip at all (an end on its top) is skipped. */
  const pageOf = (offset: number) => {
    let page = 1;
    while (page <= lastEnd && offset >= startOf(page + 1) - EPS) page++;
    if (page > lastEnd) page = Math.max(page, Math.floor((offset - startOf(lastEnd + 1)) / stride + EPS) + lastEnd + 1);
    return page;
  };
  return {
    area,
    origin,
    stride,
    bottomOf,
    startOf,
    pageOf,
    /** The strip offset of a stored place. */
    flowOf: (page: number, y: number) => startOf(Math.max(1, Math.round(page))) + (y - origin),
  };
}

/**
 * Whether a region is outside the printable area: wholly in the top or bottom margin, or wholly beside
 * the printable area. It was put there on purpose and the line commands never move it nor count it.
 * One that only reaches into a margin flows with the rest; one less than a grid step past the bottom
 * margin was rounded there, not placed there, and flows as well.
 */
function outsideMargins(area: ReturnType<typeof printableArea>, region: LineRegion): boolean {
  const top = region.y - (region.rise ?? 0);
  if (top > area.bottom + GRID_PT - EPS) return true;
  if (top < area.top - EPS && top + (region.h ?? 0) <= area.top + EPS) return true;
  if (region.x !== undefined && region.w !== undefined && region.w > EPS) {
    if (region.x + region.w <= area.left + EPS || region.x >= area.right - EPS) return true;
  }
  return false;
}

/** A change of the author's breaks that comes with a shift. */
type BreakChange = { add?: { page: number; y: number }; removePage?: number };

/**
 * Moves the content at or after `at` by `amount` points along the strip, with the author's breaks
 * after it, applies `change` to the breaks, and cuts the pages again from the first page that can
 * differ. Every region keeps its place in the strip, so its distance to every other region.
 */
function relayout(
  setup: FlowSetup,
  regions: readonly LineRegion[],
  at: { page: number; y: number },
  amount: number,
  view: "page" | "draft",
  change: BreakChange = {},
): FlowShift {
  const { area, origin, stride, startOf, pageOf, flowOf } = flowFrame(setup, view);
  const insertion = flowOf(at.page, at.y);
  const atPage = Math.max(1, Math.round(at.page));
  const breaks = setup.breaks ?? [];
  const removed = (entry: PageEnd) => !entry.auto && change.removePage !== undefined && Math.round(entry.page) === change.removePage;
  // The first page whose cut can change: the one the point is on, or the one the content is pulled
  // back to. The pages before it keep their ends.
  const firstPage = Math.max(1, Math.min(atPage, amount < 0 ? pageOf(insertion + amount) : atPage));
  const firstStart = startOf(firstPage);
  // Nothing moves above the top of the sheet.
  const moved = (offset: number) => (offset >= insertion - EPS ? Math.max(0, offset + amount) : offset);
  const authored = breaks
    .filter((entry) => !entry.auto && !removed(entry) && Math.round(entry.page) >= firstPage)
    .map((entry) => moved(flowOf(entry.page, entry.y)));
  if (change.add) authored.push(flowOf(change.add.page, change.add.y));
  authored.sort((a, b) => a - b);

  // The rows of the strip from the first page on: regions side by side whose drawn extents overlap,
  // in the order of their drawn tops. A row is never split across two pages when it fits on one.
  type Placed = { region: LineRegion; offset: number; top: number; bottom: number };
  const placed: Placed[] = [];
  for (const region of regions) {
    if (outsideMargins(area, region)) continue;
    const stored = flowOf(region.page, region.y);
    const offset = flowOf(region.page, region.selectionY ?? region.y) >= insertion - EPS ? Math.max(0, stored + amount) : stored;
    const top = offset - (region.rise ?? 0);
    if (top < firstStart - EPS && stored < firstStart - EPS) continue;
    placed.push({ region, offset, top, bottom: Math.max(top + (region.h ?? 0), offset) });
  }
  placed.sort((a, b) => a.top - b.top || a.offset - b.offset);
  type Row = { top: number; bottom: number; members: Placed[] };
  const rows: Row[] = [];
  for (const entry of placed) {
    const last = rows[rows.length - 1];
    if (last && entry.top < last.bottom - EPS) {
      last.members.push(entry);
      last.bottom = Math.max(last.bottom, entry.bottom);
    } else {
      rows.push({ top: entry.top, bottom: entry.bottom, members: [entry] });
    }
  }

  // Cut the pages: a page ends at the bottom margin, at an author's break, or before the first row
  // that would reach past either (an automatic end). A row taller than a page starts at a top.
  const ends: PageEnd[] = breaks
    .filter((entry) => Math.round(entry.page) < firstPage && !removed(entry))
    .map((entry) => ({ page: Math.round(entry.page), y: entry.y, ...(entry.auto ? { auto: true } : {}) }));
  const spans: { page: number; start: number; end: number }[] = [];
  const pageOfRow = new Map<Row, { page: number; start: number }>();
  let page = firstPage;
  let start = firstStart;
  let row = 0;
  let next = 0;
  while (next < authored.length && authored[next] < start - EPS) next++;
  while (row < rows.length || next < authored.length) {
    let end = start + stride;
    let byBreak = false;
    if (next < authored.length && authored[next] <= end + EPS) {
      end = Math.max(start, authored[next]);
      byBreak = true;
    }
    let cut = false;
    for (; row < rows.length; row++) {
      const current = rows[row];
      if (current.top >= end - EPS) break;
      if (current.bottom > end + EPS && current.top > start + EPS && current.bottom - current.top <= stride + EPS) {
        end = current.top;
        cut = true;
        byBreak = false;
        break;
      }
      pageOfRow.set(current, { page, start });
    }
    if (byBreak) {
      ends.push({ page, y: tidy(origin + end - start) });
      next++;
    } else if (cut) {
      ends.push({ page, y: tidy(origin + end - start), auto: true });
    }
    spans.push({ page, start, end });
    start = end;
    page++;
  }

  const moves: FlowPlace[] = [];
  for (const current of rows) {
    const home = pageOfRow.get(current);
    if (!home) continue;
    for (const member of current.members) {
      const y = tidy(origin + member.offset - home.start);
      if (home.page !== Math.round(member.region.page) || Math.abs(y - member.region.y) > EPS) {
        moves.push({ id: member.region.id, page: home.page, y });
      }
    }
  }

  /** The page and y of a strip offset after the cut, the crosshair's place. */
  const placeOf = (offset: number): { page: number; y: number } => {
    let place: { page: number; y: number };
    if (offset < firstStart - EPS) {
      const before = pageOf(offset);
      place = { page: before, y: origin + offset - startOf(before) };
    } else {
      const span = spans.find((candidate) => offset < candidate.end - EPS);
      if (span) place = { page: span.page, y: origin + offset - span.start };
      else {
        const last = spans[spans.length - 1];
        const from = last ? last.end : firstStart;
        const after = Math.floor((offset - from) / stride + EPS);
        place = { page: (last ? last.page + 1 : firstPage) + after, y: origin + offset - from - after * stride };
      }
    }
    const y = snapToGrid(Math.max(origin, place.y));
    // The crosshair never stays past the end of the printable area: it goes on to the next page.
    return y > area.bottom + EPS ? { page: place.page + 1, y: snapToGrid(origin) } : { page: place.page, y };
  };

  ends.sort((a, b) => a.page - b.page);
  return { moves, at: placeOf(insertion + amount), breaks: ends };
}

/** Rounds away the binary noise of the strip arithmetic. */
const tidy = (value: number) => Math.round(value * 1e6) / 1e6;

/**
 * The effect of shifting the content at or after `at` (a stored position) by `amount` points along the
 * strip: everything after the point moves, the author's breaks with it, and the pages are cut again.
 * The distances between the regions are kept, so a negative shift of the same amount puts everything
 * back. `at` itself moves with the strip, which is how the crosshair advances onto a new line.
 */
export function shiftFlow(
  setup: FlowSetup,
  regions: readonly LineRegion[],
  at: { page: number; y: number },
  amount: number,
  view: "page" | "draft" = "page",
): FlowShift {
  // A zero shift moves nothing at all.
  if (amount === 0) return { moves: [], at: { page: Math.max(1, Math.round(at.page)), y: snapToGrid(at.y) }, breaks: [...(setup.breaks ?? [])] };
  return relayout(setup, regions, at, amount, view);
}

/**
 * The effect of inserting one worksheet line at `at` (a crosshair position, points): the regions at
 * or below it move `WORKSHEET_LINE_PT` down and the crosshair follows onto the new line, on the next
 * page when the line falls past the end of its page.
 */
export function insertWorksheetLine(
  setup: FlowSetup,
  regions: readonly LineRegion[],
  at: { page: number; y: number },
  view: "page" | "draft" = "page",
): LineInsertion {
  const shifted = shiftFlow(setup, regions, at, WORKSHEET_LINE_PT, view);
  return { moves: shifted.moves, crosshair: shifted.at, breaks: shifted.breaks };
}

/**
 * `count` worksheet lines inserted one after the other, as `count` presses of Enter: each line goes
 * where the crosshair moved to after the previous one. One set of moves, the final places.
 */
export function insertWorksheetLines(
  setup: FlowSetup,
  regions: readonly LineRegion[],
  at: { page: number; y: number },
  count: number,
  view: "page" | "draft" = "page",
): LineInsertion {
  return repeatInsertion(setup, regions, at, count, (current, point, ends) => insertWorksheetLine(ends, current, point, view));
}

/** Applies `step` `count` times, each on the places and page ends the previous step left, and merges the moves. */
function repeatInsertion(
  setup: FlowSetup,
  regions: readonly LineRegion[],
  at: { page: number; y: number },
  count: number,
  step: (regions: readonly LineRegion[], at: { page: number; y: number }, setup: FlowSetup) => LineInsertion,
): LineInsertion {
  let current = regions;
  let point = at;
  let ends = setup;
  const moved = new Map<string, FlowPlace>();
  for (let i = 0; i < Math.max(1, count); i++) {
    const insertion = step(current, point, ends);
    for (const move of insertion.moves) moved.set(move.id, move);
    const stepMoves = new Map(insertion.moves.map((move) => [move.id, move]));
    current = current.map((region) => {
      const move = stepMoves.get(region.id);
      if (!move) return region;
      return { ...region, ...move, ...(region.selectionY === undefined ? {} : { selectionY: move.y + region.selectionY - region.y }) };
    });
    point = insertion.crosshair;
    ends = { ...ends, breaks: insertion.breaks };
  }
  return { moves: [...moved.values()], crosshair: point, breaks: [...(ends.breaks ?? [])] };
}

/**
 * The blank space below `at`, in points: the distance along the strip to the nearest region at or
 * after it, or `null` when there is nothing below. Never negative.
 */
export function blankSpaceBelow(
  setup: FlowSetup,
  regions: readonly LineRegion[],
  at: { page: number; y: number },
  view: "page" | "draft" = "page",
): number | null {
  const { area, flowOf } = flowFrame(setup, view);
  const insertion = flowOf(at.page, at.y);
  let blank = Infinity;
  for (const region of regions) {
    if (outsideMargins(area, region)) continue;
    const flow = flowOf(region.page, region.selectionY ?? region.y);
    if (flow < insertion - EPS) continue;
    blank = Math.min(blank, flow - insertion);
  }
  return blank === Infinity ? null : Math.max(0, blank);
}

/**
 * The effect of removing one worksheet line of space at `at`: the content at
 * or after the point moves up by one line, and by less when there is less blank space below it, so
 * nothing ends up above the point or on top of what is above it. Nothing moves — and no undo step is
 * made — when the content already touches the point or when there is nothing below.
 */
export function removeWorksheetLine(
  setup: FlowSetup,
  regions: readonly LineRegion[],
  at: { page: number; y: number },
  view: "page" | "draft" = "page",
): FlowShift {
  const blank = blankSpaceBelow(setup, regions, at, view);
  const amount = Math.min(WORKSHEET_LINE_PT, blank ?? 0);
  if (amount <= 0) return { moves: [], at, breaks: [...(setup.breaks ?? [])] };
  return shiftFlow(setup, regions, at, -amount, view);
}

/** A region as the space above the crosshair needs it: its stored place and its height, points. */
export type SizedLineRegion = LineRegion & { h: number };

/**
 * The blank space above `at`, in points: the distance along the strip from the
 * lowest bottom edge of the regions that start above it, or from the top of the sheet when none does.
 * Never negative: a region that reaches down to the line, or past it, leaves no space.
 */
export function blankSpaceAbove(
  setup: FlowSetup,
  regions: readonly SizedLineRegion[],
  at: { page: number; y: number },
  view: "page" | "draft" = "page",
): number {
  const { area, flowOf } = flowFrame(setup, view);
  const insertion = flowOf(at.page, at.y);
  let bottom = 0;
  for (const region of regions) {
    if (outsideMargins(area, region)) continue;
    const flow = flowOf(region.page, region.selectionY ?? region.y);
    if (flow >= insertion - EPS) continue;
    bottom = Math.max(bottom, flow + (region.selectionY === undefined ? Math.max(0, region.h - (region.rise ?? 0)) : region.h));
  }
  return Math.max(0, insertion - bottom);
}

/**
 * The effect of Backspace on empty worksheet space: one line of the blank
 * space above `at` goes away, as Backspace on an empty line of a text editor. The point and everything
 * at or after it move up by one line, and by less when there is less blank space above, so nothing
 * ends up on what is above it. `at` is where the crosshair goes; it equals the input when there is no
 * blank space above.
 */
export function removeWorksheetLineAbove(
  setup: FlowSetup,
  regions: readonly SizedLineRegion[],
  at: { page: number; y: number },
  view: "page" | "draft" = "page",
): FlowShift {
  const amount = Math.min(WORKSHEET_LINE_PT, blankSpaceAbove(setup, regions, at, view));
  if (amount <= 0) return { moves: [], at, breaks: [...(setup.breaks ?? [])] };
  return shiftFlow(setup, regions, at, -amount, view);
}

// ---- lines inside an area ---------------------------------------

/** An area as the line commands need it: its start in the flow and its band height, points. */
export type LineArea = { id: string; page: number; y: number; height: number };

/** The new band height of an area, which travels with the moves in one undo step. */
export type AreaChange = { id: string; height: number };

/** A flow shift that also resizes the band of the area the point is in. */
export type AreaFlowShift = FlowShift & { area: AreaChange | null };

/**
 * The area whose body holds `at` (a stored position): below its header and above its end line. A
 * point on the header or outside every band is not inside an area, and a line there goes before the
 * area (`lineInsertionPoint`).
 */
export function areaBodyAt(
  setup: FlowSetup,
  areas: readonly LineArea[],
  at: { page: number; y: number },
  view: "page" | "draft" = "page",
): LineArea | null {
  const { flowOf } = flowFrame(setup, view);
  const point = flowOf(at.page, at.y);
  return (
    areas.find((area) => {
      const start = flowOf(area.page, area.y);
      return point >= start + AREA_HEADER_PT - EPS && point < start + area.height - EPS;
    }) ?? null
  );
}

/** Whole grid steps: a band height is one, so a line removed in an area is rounded down to it. */
const wholeSteps = (amount: number): number => Math.floor(amount / GRID_PT + EPS) * GRID_PT;

/**
 * A worksheet line inserted inside the body of `area`: the content at or below the point moves one
 * line down, as anywhere else, and the band grows by the same line so its members stay inside it.
 * The crosshair follows onto the new line.
 */
export function insertWorksheetLineInArea(
  setup: FlowSetup,
  regions: readonly LineRegion[],
  area: LineArea,
  at: { page: number; y: number },
  view: "page" | "draft" = "page",
  count = 1,
): LineInsertion & { area: AreaChange } {
  const lines = Math.max(1, count);
  const insertion = repeatInsertion(setup, regions, at, lines, (current, point, ends) => {
    const shifted = shiftFlow(ends, current, point, WORKSHEET_LINE_PT, view);
    return { moves: shifted.moves, crosshair: shifted.at, breaks: shifted.breaks };
  });
  return { ...insertion, area: { id: area.id, height: area.height + lines * WORKSHEET_LINE_PT } };
}

/**
 * Remove Space inside the body of `area`: the content after the point moves up by one line and
 * the band gets shorter by the same amount. The amount is less when the blank space below the point
 * is less, when the end line is nearer, or when the band would go under its minimum height.
 */
export function removeWorksheetLineInArea(
  setup: FlowSetup,
  regions: readonly LineRegion[],
  area: LineArea,
  at: { page: number; y: number },
  view: "page" | "draft" = "page",
): AreaFlowShift {
  const { flowOf } = flowFrame(setup, view);
  const room = flowOf(area.page, area.y) + area.height - flowOf(at.page, at.y);
  const blank = blankSpaceBelow(setup, regions, at, view) ?? Infinity;
  const amount = wholeSteps(Math.min(WORKSHEET_LINE_PT, blank, room, area.height - MIN_AREA_PT));
  if (amount <= 0) return { moves: [], at, breaks: [...(setup.breaks ?? [])], area: null };
  const shifted = shiftFlow(setup, regions, at, -amount, view);
  return { ...shifted, area: { id: area.id, height: area.height - amount } };
}

/**
 * Backspace on empty space inside the body of `area`: one line of the blank space above the
 * point goes away. The header stands for the area itself, and the members above the point count by
 * their own height, so the band is not a wall; the band gets shorter by the same amount.
 */
export function removeWorksheetLineAboveInArea(
  setup: FlowSetup,
  regions: readonly SizedLineRegion[],
  area: LineArea,
  at: { page: number; y: number },
  view: "page" | "draft" = "page",
): AreaFlowShift {
  const others = regions.filter((region) => region.id !== area.id);
  const header = { id: area.id, page: area.page, y: area.y, h: AREA_HEADER_PT };
  const blank = blankSpaceAbove(setup, [...others, header], at, view);
  const amount = wholeSteps(Math.min(WORKSHEET_LINE_PT, blank, area.height - MIN_AREA_PT));
  if (amount <= 0) return { moves: [], at, breaks: [...(setup.breaks ?? [])], area: null };
  const shifted = shiftFlow(setup, regions, at, -amount, view);
  return { ...shifted, area: { id: area.id, height: area.height - amount } };
}

// ---- page breaks ---------------------------------------

/**
 * The effect of adding a page break at `at`: the page ends at the caret line and the content at or
 * after it continues on the next page, each region as far below the top margin as it was below the
 * line. Nothing moves along the strip, so removing the break puts the pages back.
 */
export function addPageBreakShift(
  setup: FlowSetup,
  regions: readonly LineRegion[],
  at: { page: number; y: number },
  view: "page" | "draft" = "page",
): FlowShift {
  const point = { page: Math.max(1, Math.round(at.page)), y: snapToGrid(at.y) };
  const shifted = relayout(setup, regions, point, 0, view, { add: point });
  return { ...shifted, at: point };
}

/**
 * The effect of removing the author's page break of `at.page`: the content after it comes back to
 * where the strip puts it, the inverse of {@link addPageBreakShift}.
 */
export function removePageBreakShift(
  setup: FlowSetup,
  regions: readonly LineRegion[],
  at: { page: number; y: number },
  view: "page" | "draft" = "page",
): FlowShift {
  const page = Math.max(1, Math.round(at.page));
  const shifted = relayout(setup, regions, { page, y: at.y }, 0, view, { removePage: page });
  return { ...shifted, at };
}

/**
 * The author's page break a key on the sheet removes, or `null`: **Delete** with the
 * crosshair directly above a break — on the page the break ends, at or below its line — and
 * **Backspace** with the crosshair directly below one — on the first worksheet line of the page after
 * a page that ends with a break. An automatic end is never removed by a key.
 */
export function pageBreakAtKey(
  setup: FlowSetup,
  breaks: readonly PageEnd[],
  at: { page: number; y: number },
  key: "Delete" | "Backspace",
  view: "page" | "draft" = "page",
): { page: number; y: number } | null {
  const authored = breaks.filter((entry) => !entry.auto);
  const found =
    key === "Delete"
      ? authored.find((entry) => entry.page === at.page && at.y >= entry.y - EPS)
      : at.y < flowFrame(setup, view).origin + WORKSHEET_LINE_PT - EPS
        ? authored.find((entry) => entry.page === at.page - 1)
        : undefined;
  return found ? { page: found.page, y: found.y } : null;
}
