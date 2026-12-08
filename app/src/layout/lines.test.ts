import { describe, expect, it } from "vitest";
import type { PageSetup } from "../equavelaApi";
import {
  areaBodyAt,
  insertWorksheetLine,
  insertWorksheetLines,
  insertWorksheetLineInArea,
  lineInsertionPoint,
  removeWorksheetLineAboveInArea,
  removeWorksheetLineInArea,
  WORKSHEET_LINE_PT,
  type FlowSetup,
  type LineArea,
  type LineRegion,
  type PageEnd,
} from "./lines";

// A4 with the reference application's default margins: printable y from 72 to 769.89, so the flow of a page is 697.89 pt.
const setup: PageSetup = {
  size: "A4",
  width: 595.28,
  height: 841.89,
  margins: { top: 72, right: 54, bottom: 72, left: 54 },
  header: { left: "", center: "", right: "" },
  footer: { left: "", center: "", right: "" },
};
const at = (id: string, page: number, y: number): LineRegion => ({ id, page, y });
const moved = (result: ReturnType<typeof insertWorksheetLine>, id: string) =>
  result.moves.find((move) => move.id === id);
/** The regions and page ends a line command leaves, for the next command to read. */
const after = (
  setup: FlowSetup,
  regions: readonly LineRegion[],
  result: { moves: readonly { id: string; page: number; y: number }[]; breaks: readonly PageEnd[] },
): { setup: FlowSetup; regions: LineRegion[] } => ({
  setup: { ...setup, breaks: result.breaks },
  regions: regions.map((region) => {
    const move = result.moves.find((m) => m.id === region.id);
    if (!move) return region;
    return { ...region, page: move.page, y: move.y, ...(region.selectionY === undefined ? {} : { selectionY: region.selectionY + move.y - region.y }) };
  }),
});

describe("inserting several worksheet lines at once (a held Enter)", () => {
  it("gives the same places as as many single Enters, across a page break too", () => {
    const regions = [at("a", 1, 600), at("b", 1, 740), at("c", 1, 768), at("d", 2, 72)];
    for (const count of [1, 3, 12, 40]) {
      let current: LineRegion[] = regions;
      let point = { page: 1, y: 120 };
      for (let i = 0; i < count; i++) {
        const one = insertWorksheetLine(setup, current, point);
        current = current.map((region) => one.moves.find((move) => move.id === region.id) ?? region);
        point = one.crosshair;
      }
      const many = insertWorksheetLines(setup, regions, { page: 1, y: 120 }, count);
      const after = regions.map((region) => many.moves.find((move) => move.id === region.id) ?? region);
      expect(after).toEqual(current);
      expect(many.crosshair).toEqual(point);
    }
  });
});

describe("inserting a worksheet line at the crosshair", () => {
  it("moves content whose visible top is below the line, even beside a tall expression", () => {
    const regions: LineRegion[] = [
      { id: "equation", page: 1, y: 300, selectionY: 180, h: 180, rise: 120 },
      { id: "heading", page: 1, y: 240, selectionY: 240, h: 24 },
    ];
    const result = insertWorksheetLines(setup, regions, { page: 1, y: 210 }, 2);
    expect(result.moves.find((move) => move.id === "equation")).toBeUndefined();
    expect(result.moves.find((move) => move.id === "heading")).toEqual({ id: "heading", page: 1, y: 270 });
  });
  it("moves the regions at or below the crosshair down one line and leaves the ones above", () => {
    const result = insertWorksheetLine(setup, [at("above", 1, 72), at("on", 1, 120), at("below", 1, 300)], {
      page: 1,
      y: 120,
    });
    expect(moved(result, "above")).toBeUndefined();
    expect(moved(result, "on")).toEqual({ id: "on", page: 1, y: 120 + WORKSHEET_LINE_PT });
    expect(moved(result, "below")).toEqual({ id: "below", page: 1, y: 300 + WORKSHEET_LINE_PT });
    // The crosshair moves onto the new line, on the same page.
    expect(result.crosshair).toEqual({ page: 1, y: 120 + WORKSHEET_LINE_PT });
  });

  it("keeps the distances between the regions when one of them continues on the next page", () => {
    // Two rows on the last lines of page 1, 12 pt apart: one 15 pt line pushes the first across the
    // bottom margin (769.89 pt), so it starts page 2 and the second follows it.
    const result = insertWorksheetLine(setup, [{ id: "first", page: 1, y: 747, h: 9 }, { id: "second", page: 1, y: 759, h: 9 }], { page: 1, y: 72 });
    expect(moved(result, "first")).toEqual({ id: "first", page: 2, y: 72 });
    // The gap between them survives the page end exactly.
    expect(moved(result, "second")).toEqual({ id: "second", page: 2, y: 84 });
    // Page 1 now ends where the first row was cut off.
    expect(result.breaks).toEqual([{ page: 1, y: 762, auto: true }]);
  });

  it("moves content of later pages too, so nothing is left behind above the new line", () => {
    const result = insertWorksheetLine(setup, [at("page2", 2, 72), at("page3", 3, 72)], { page: 1, y: 600 });
    expect(moved(result, "page2")).toEqual({ id: "page2", page: 2, y: 72 + WORKSHEET_LINE_PT });
    expect(moved(result, "page3")).toEqual({ id: "page3", page: 3, y: 72 + WORKSHEET_LINE_PT });
  });

  it("advances the crosshair onto a new page at the end of the sheet", () => {
    // At the bottom margin the inserted line does not fit on page 1 any more: page 2 exists and the
    // crosshair is one line below the top of its printable area.
    const result = insertWorksheetLine(setup, [at("last", 1, 100)], { page: 1, y: 769.89 });
    expect(result.crosshair.page).toBe(2);
    expect(result.crosshair.y).toBeCloseTo(72 + WORKSHEET_LINE_PT, 6);
    // Nothing was at or below the crosshair: only the crosshair moves, the sheet itself is untouched.
    expect(result.moves).toEqual([]);
  });

  it("stays inside the printable area of the current page while there is room left", () => {
    const result = insertWorksheetLine(setup, [], { page: 1, y: 600 });
    expect(result.crosshair).toEqual({ page: 1, y: 600 + WORKSHEET_LINE_PT });
  });

  it("never moves content into a margin, in the draft view too", () => {
    // A region on the last line of the printable area goes on to the next page, not into the margin.
    for (const view of ["page", "draft"] as const) {
      const result = insertWorksheetLine(setup, [{ id: "last", page: 1, y: 750, h: 12 }], { page: 1, y: 600 }, view);
      expect(moved(result, "last")).toEqual({ id: "last", page: 2, y: 72 });
    }
    // A region placed in a margin on purpose stays where it is.
    const result = insertWorksheetLine(setup, [at("note", 1, 21), at("footer", 1, 800), at("body", 1, 300)], { page: 1, y: 100 }, "draft");
    expect(moved(result, "note")).toBeUndefined();
    expect(moved(result, "footer")).toBeUndefined();
    expect(moved(result, "body")).toEqual({ id: "body", page: 1, y: 300 + WORKSHEET_LINE_PT });
  });

  it("moves a region whole to the next page when its bottom would reach into the margin", () => {
    // 60 pt tall, ending at 759: one line more and it would end at 774, past the bottom margin (769.89).
    const regions: LineRegion[] = [{ id: "tall", page: 1, y: 699, h: 60 }, { id: "after", page: 1, y: 762, h: 6 }];
    const result = insertWorksheetLine(setup, regions, { page: 1, y: 600 });
    expect(moved(result, "tall")).toEqual({ id: "tall", page: 2, y: 72 });
    // What follows keeps its distance below it.
    expect(moved(result, "after")?.page).toBe(2);
    expect(moved(result, "after")!.y).toBeCloseTo(72 + 63, 0);
    // Delete puts back exactly what Enter moved: page 1 holds the rows again and its end goes.
    const pushed = after(setup, regions, result);
    const back = removeWorksheetLine(pushed.setup, pushed.regions, { page: 1, y: 600 });
    expect(after(pushed.setup, pushed.regions, back).regions).toEqual(regions);
    expect(back.breaks).toEqual([]);
    // A tall image at the top of page 2 that does not fit below the crosshair stays where it is: the
    // strip moves up, but the image still starts the page and what follows keeps its distance to it.
    const image: LineRegion[] = [{ id: "image", page: 2, y: 72, h: 500 }, { id: "below", page: 2, y: 600, h: 20 }];
    const pulled = removeWorksheetLine(setup, image, { page: 1, y: 600 });
    expect(pulled.moves).toEqual([]);
    expect(pulled.breaks).toEqual([{ page: 1, y: BOTTOM - WORKSHEET_LINE_PT, auto: true }]);
    // A region only reaching into the top margin flows with the rest, so nothing passes it.
    const reaching = removeWorksheetLine(setup, [{ id: "big", page: 1, y: 60, h: 200 }, { id: "after", page: 1, y: 300, h: 20 }], { page: 1, y: 40 });
    expect(reaching.moves.find((move) => move.id === "big")).toBeDefined();
    // A region taller than the printable area starts at a top anyway.
    const huge = insertWorksheetLine(setup, [{ id: "huge", page: 1, y: 72, h: 900 }], { page: 1, y: 72 });
    expect(moved(huge, "huge")).toEqual({ id: "huge", page: 1, y: 72 + WORKSHEET_LINE_PT });
  });
});

describe("the point a line is inserted at", () => {
  const bands = [{ page: 1, y: 200, height: 120 }];

  it("is the crosshair itself outside an area", () => {
    expect(lineInsertionPoint(bands, 1, 190)).toEqual({ page: 1, y: 190 });
    expect(lineInsertionPoint(bands, 1, 320)).toEqual({ page: 1, y: 320 });
    expect(lineInsertionPoint(bands, 2, 240)).toEqual({ page: 2, y: 240 });
  });

  it("is the top of the area band the crosshair is inside, so the band and its members move together", () => {
    expect(lineInsertionPoint(bands, 1, 200)).toEqual({ page: 1, y: 200 });
    expect(lineInsertionPoint(bands, 1, 260)).toEqual({ page: 1, y: 200 });
  });
});

// ---- page breaks and space ----------------------

import {
  addPageBreakShift,
  blankSpaceAbove,
  blankSpaceBelow,
  pageBreakAtKey,
  removePageBreakShift,
  removeWorksheetLine,
  removeWorksheetLineAbove,
  shiftFlow,
} from "./lines";

// The page view's frame: the printable area of A4, from y = 72 to y = 769.89 (697.89 pt). The
// coordinates below are multiples of the 3 pt grid, so a shift that keeps a distance keeps it exactly.
const BOTTOM = 769.89;

const near = (value: number | undefined, expected: number) => {
  expect(value).toBeDefined();
  expect(Math.abs((value as number) - expected)).toBeLessThanOrEqual(1.5);
};
const place = (result: { moves: { id: string; page: number; y: number }[] }, id: string) =>
  result.moves.find((move) => move.id === id);

describe("shifting the flow", () => {
  it("moves the regions at or after the point and leaves the ones above", () => {
    const result = shiftFlow(setup, [at("above", 1, 102), at("on", 1, 300), at("below", 1, 396)], { page: 1, y: 300 }, 60);
    expect(place(result, "above")).toBeUndefined();
    expect(place(result, "on")).toEqual({ id: "on", page: 1, y: 360 });
    expect(place(result, "below")).toEqual({ id: "below", page: 1, y: 456 });
    // The point itself comes back with the shift, which is how a break lands on the next page.
    expect(result.at).toEqual({ page: 1, y: 360 });
  });

  it("does not move content above the top of the sheet when the shift is negative", () => {
    const result = shiftFlow(setup, [at("first", 1, 72), at("second", 1, 201)], { page: 1, y: 72 }, -1000);
    expect(place(result, "first")).toBeUndefined();
    expect(place(result, "second")).toEqual({ id: "second", page: 1, y: 72 });
  });

  it("moves nothing at all for a zero shift", () => {
    expect(shiftFlow(setup, [at("region", 1, 201)], { page: 1, y: 201 }, 0).moves).toEqual([]);
  });
});

describe("adding a page break", () => {
  it("frees the rest of the page, so content at or below the caret line continues on the next page", () => {
    const result = addPageBreakShift(
      setup,
      [at("above", 1, 201), at("on", 1, 300), at("later", 1, 396), at("onPage2", 2, 72)],
      { page: 1, y: 300 },
    );
    // Everything above the line stays; the break makes the space from 300 to the bottom margin blank,
    // so the line itself becomes the top of the next page and what follows keeps its distance.
    expect(place(result, "above")).toBeUndefined();
    expect(place(result, "on")).toEqual({ id: "on", page: 2, y: 72 });
    expect(place(result, "later")).toEqual({ id: "later", page: 2, y: 168 });
    // The content of page 2 moves down by the same space: the distances in the flow are kept.
    expect(place(result, "onPage2")?.page).toBe(2);
    near(place(result, "onPage2")?.y, 541.89);
  });

  it("keeps the gap between two regions that continue on the next page", () => {
    const result = addPageBreakShift(setup, [at("a", 1, 396), at("b", 1, 495)], { page: 1, y: 300 });
    const a = place(result, "a")!;
    const b = place(result, "b")!;
    expect(a.page).toBe(2);
    expect(b.page).toBe(2);
    expect(b.y - a.y).toBe(99);
  });

  it("moves nothing when the caret line is already the bottom margin", () => {
    const result = addPageBreakShift(setup, [at("region", 1, 768)], { page: 1, y: BOTTOM });
    expect(result.moves).toEqual([]);
  });
});

describe("removing a page break", () => {
  it("is the inverse of adding it", () => {
    const regions = [at("above", 1, 201), at("below", 1, 351), at("page2", 2, 72)];
    const added = addPageBreakShift(setup, regions, { page: 1, y: 300 });
    expect(added.breaks).toEqual([{ page: 1, y: 300 }]);
    const withBreak = after(setup, regions, added);
    const removed = removePageBreakShift(withBreak.setup, withBreak.regions, { page: 1, y: 300 });
    expect(removed.breaks).toEqual([]);
    for (const region of regions.slice(1)) {
      const back = place(removed, region.id);
      expect(back?.page).toBe(region.page);
      near(back?.y, region.y);
    }
    // Nothing above the break moved when it was removed.
    expect(place(removed, "above")).toBeUndefined();
  });

  it("is removed by Delete directly above it or Backspace directly below it, nowhere else", () => {
    const breaks = [{ page: 1, y: 300 }, { page: 2, y: 402 }];
    // Delete: on the page the break ends, at or below its line (where Add Page Break left the crosshair).
    expect(pageBreakAtKey(setup, breaks, { page: 1, y: 300 }, "Delete")).toEqual({ page: 1, y: 300 });
    expect(pageBreakAtKey(setup, breaks, { page: 1, y: 501 }, "Delete")).toEqual({ page: 1, y: 300 });
    expect(pageBreakAtKey(setup, breaks, { page: 1, y: 270 }, "Delete")).toBeNull();
    expect(pageBreakAtKey(setup, breaks, { page: 3, y: 72 }, "Delete")).toBeNull();
    // Backspace: the first worksheet line of the next page (72 + WORKSHEET_LINE_PT pt in the page view).
    expect(pageBreakAtKey(setup, breaks, { page: 2, y: 72 }, "Backspace")).toEqual({ page: 1, y: 300 });
    expect(pageBreakAtKey(setup, breaks, { page: 3, y: 72 + WORKSHEET_LINE_PT - 3 }, "Backspace")).toEqual({ page: 2, y: 402 });
    // One whole worksheet line below the page's top margin is no longer "directly below" the break.
    expect(pageBreakAtKey(setup, breaks, { page: 2, y: 72 + WORKSHEET_LINE_PT }, "Backspace")).toBeNull();
    expect(pageBreakAtKey(setup, breaks, { page: 1, y: 72 }, "Backspace")).toBeNull();
    // The draft view flows through the printable area as the page view does.
    expect(pageBreakAtKey(setup, breaks, { page: 2, y: 72 }, "Backspace", "draft")).toEqual({ page: 1, y: 300 });
  });

  it("moves with the content when lines are inserted above it, and Backspace brings it back", () => {
    let state = { setup: { ...setup, breaks: [{ page: 1, y: 300 }] } as FlowSetup, regions: [
      { id: "a", page: 1, y: 250, h: 20 },
      { id: "next", page: 2, y: 72, h: 20 },
    ] as LineRegion[] };
    const initial = state;
    let point = { page: 1, y: 120 };
    for (let i = 0; i < 4; i++) {
      const step = insertWorksheetLine(state.setup, state.regions, point);
      state = after(state.setup, state.regions, step);
      point = step.crosshair;
    }
    // The break is 60 pt lower and the next page did not move: it starts after the break as before.
    expect(state.setup.breaks).toEqual([{ page: 1, y: 360 }]);
    expect(state.regions).toEqual([{ id: "a", page: 1, y: 310, h: 20 }, { id: "next", page: 2, y: 72, h: 20 }]);
    // Delete directly above the moved break finds it there.
    expect(pageBreakAtKey(state.setup, state.setup.breaks!, { page: 1, y: 360 }, "Delete")).toEqual({ page: 1, y: 360 });
    for (let i = 0; i < 4; i++) {
      const step = removeWorksheetLineAbove(state.setup, state.regions.map((region) => ({ ...region, h: region.h ?? 0 })), point);
      state = after(state.setup, state.regions, step);
      point = step.at;
    }
    expect(state).toEqual(initial);
  });

  it("keeps the next page in step with the content before the break once that content fills its page", () => {
    // Content pushed past the bottom margin before the break starts a page of its own, and the page
    // after the break follows it.
    const broken = { ...setup, breaks: [{ page: 1, y: 760 }] };
    const result = insertWorksheetLine(broken, [{ id: "full", page: 1, y: 740, h: 20 }, { id: "next", page: 2, y: 72, h: 20 }], { page: 1, y: 300 });
    expect(moved(result, "full")).toEqual({ id: "full", page: 2, y: 72 });
    expect(moved(result, "next")).toEqual({ id: "next", page: 3, y: 72 });
    expect(result.breaks).toEqual([{ page: 1, y: 755, auto: true }, { page: 2, y: 92 }]);
  });
});

describe("removing one line of space", () => {
  it("moves the content below up by one line", () => {
    const result = removeWorksheetLine(setup, [at("above", 1, 102), at("below", 1, 261)], { page: 1, y: 201 });
    expect(place(result, "above")).toBeUndefined();
    expect(place(result, "below")).toEqual({ id: "below", page: 1, y: 261 - WORKSHEET_LINE_PT });
  });

  it("never closes more space than there is, so nothing overlaps what is above", () => {
    // A region 9 pt below the crosshair has less blank space below it than one 15 pt line: only that
    // blank space goes, and the region lands exactly on the caret line, not above it.
    const result = removeWorksheetLine(setup, [at("close", 1, 210)], { page: 1, y: 201 });
    expect(place(result, "close")).toEqual({ id: "close", page: 1, y: 201 });
    // Content on the caret line itself has no space below it.
    expect(removeWorksheetLine(setup, [at("on", 1, 201)], { page: 1, y: 201 }).moves).toEqual([]);
    // Nothing below: nothing to remove, and no undo step.
    expect(removeWorksheetLine(setup, [at("above", 1, 102)], { page: 1, y: 201 }).moves).toEqual([]);
  });

  it("measures blank space from a tall region's displayed top", () => {
    const rising: LineRegion = { id: "vector", page: 1, y: 300, selectionY: 240, h: 100, rise: 60 };
    expect(blankSpaceBelow(setup, [rising], { page: 1, y: 210 })).toBe(30);
    const result = removeWorksheetLine(setup, [rising], { page: 1, y: 210 });
    expect(place(result, "vector")).toEqual({ id: "vector", page: 1, y: 285 });
  });

  it("does not pull a tall region ahead of earlier text when crossing a page", () => {
    const text: LineRegion = { id: "text", page: 1, y: 330, h: 120 };
    const vector: LineRegion = { id: "vector", page: 2, y: 72, h: 500 };
    // Pulled one line up the strip, the vector still does not fit on page 1: it keeps starting page 2.
    const result = removeWorksheetLine(setup, [text, vector], { page: 1, y: 600 });
    expect(place(result, "vector")).toBeUndefined();
    expect(result.breaks).toEqual([{ page: 1, y: BOTTOM - WORKSHEET_LINE_PT, auto: true }]);
    // It comes onto page 1 once the strip brings it high enough to fit whole there, after the text.
    const shorter = removeWorksheetLine(setup, [text, { ...vector, h: 300 }], { page: 1, y: 456 });
    expect(place(shorter, "vector")).toBeUndefined();
    const fits = removeWorksheetLine(setup, [text, { id: "vector", page: 2, y: 72, h: 10 }], { page: 1, y: 600 });
    expect(place(fits, "vector")).toEqual({ id: "vector", page: 1, y: BOTTOM - WORKSHEET_LINE_PT });
    // An area band above the crosshair is content like any other: the vector still starts page 2.
    const area: LineRegion = { id: "area", page: 1, y: 100, h: 650, isArea: true };
    const withinArea = removeWorksheetLine(setup, [area, { ...vector, h: 300 }], { page: 1, y: 600 });
    expect(place(withinArea, "vector")).toBeUndefined();
  });

  it("counts the blank space across a page break", () => {
    // The caret is 99 pt above the bottom margin and the next region is 102 pt into page 2.
    expect(blankSpaceBelow(setup, [at("page2", 2, 174)], { page: 1, y: BOTTOM - 99 })).toBeCloseTo(201, 6);
    expect(blankSpaceBelow(setup, [], { page: 1, y: 201 })).toBeNull();
  });
});

describe("removing one line of space above the crosshair", () => {
  const sized = (id: string, page: number, y: number, h: number) => ({ id, page, y, h });

  it("moves the crosshair and the content below up by one line", () => {
    const result = removeWorksheetLineAbove(setup, [sized("above", 1, 102, 24), sized("below", 1, 261, 24)], { page: 1, y: 201 });
    expect(place(result, "above")).toBeUndefined();
    expect(place(result, "below")).toEqual({ id: "below", page: 1, y: 261 - WORKSHEET_LINE_PT });
    expect(result.at).toEqual({ page: 1, y: 201 - WORKSHEET_LINE_PT });
  });

  it("never closes more space than there is above, measured from the bottom edge of the region above", () => {
    // The region above ends at 102 + 90 = 192: 9 pt of blank space above the line at 201.
    expect(blankSpaceAbove(setup, [sized("tall", 1, 102, 90)], { page: 1, y: 201 })).toBeCloseTo(9, 6);
    const result = removeWorksheetLineAbove(setup, [sized("tall", 1, 102, 90), sized("below", 1, 261, 24)], { page: 1, y: 201 });
    expect(place(result, "below")).toEqual({ id: "below", page: 1, y: 252 });
    expect(result.at).toEqual({ page: 1, y: 192 });
    // A region that reaches down to the line, or past it, leaves no space: nothing moves.
    const touching = removeWorksheetLineAbove(setup, [sized("touch", 1, 102, 120), sized("below", 1, 261, 24)], { page: 1, y: 201 });
    expect(touching.moves).toEqual([]);
    expect(touching.at).toEqual({ page: 1, y: 201 });
  });

  it("stops at the top of the sheet, and moves only the crosshair when nothing is below", () => {
    const top = setup.margins.top;
    expect(removeWorksheetLineAbove(setup, [], { page: 1, y: top }).at).toEqual({ page: 1, y: top });
    const empty = removeWorksheetLineAbove(setup, [], { page: 1, y: top + 60 });
    expect(empty.moves).toEqual([]);
    expect(empty.at.y).toBeCloseTo(top + 60 - WORKSHEET_LINE_PT, 0);
  });
});

describe("lines inside an area", () => {
  // The band starts at 102 and is 120 pt tall: header 102-123, body 123-222, end line at 222. Every
  // place is on the 3 pt grid, as the stored places of the regions are.
  const area: LineArea = { id: "ar", page: 1, y: 102, height: 120 };
  const regions = [at("ar", 1, 102), at("a", 1, 132), at("b", 1, 162), at("under", 1, 300)];

  it("finds the area only for a point in its body, not on the header or on the end line", () => {
    expect(areaBodyAt(setup, [area], { page: 1, y: 132 })?.id).toBe("ar");
    expect(areaBodyAt(setup, [area], { page: 1, y: 111 })).toBeNull();
    expect(areaBodyAt(setup, [area], { page: 1, y: 222 })).toBeNull();
    expect(areaBodyAt(setup, [area], { page: 2, y: 132 })).toBeNull();
  });

  it("grows the band by one line and moves the content at or below the point, members included", () => {
    const result = insertWorksheetLineInArea(setup, regions, area, { page: 1, y: 147 });
    expect(result.area).toEqual({ id: "ar", height: 120 + WORKSHEET_LINE_PT });
    expect(moved(result, "ar")).toBeUndefined();
    expect(moved(result, "a")).toBeUndefined();
    expect(moved(result, "b")).toEqual({ id: "b", page: 1, y: 162 + WORKSHEET_LINE_PT });
    expect(moved(result, "under")).toEqual({ id: "under", page: 1, y: 300 + WORKSHEET_LINE_PT });
    expect(result.crosshair).toEqual({ page: 1, y: 147 + WORKSHEET_LINE_PT });
  });

  it("grows the band even when nothing is below the point", () => {
    const result = insertWorksheetLineInArea(setup, [at("ar", 1, 102)], area, { page: 1, y: 150 });
    expect(result.moves).toEqual([]);
    expect(result.area.height).toBe(135);
  });

  it("shrinks the band by the line removed, less when a member is near", () => {
    const free = removeWorksheetLineInArea(setup, [at("ar", 1, 102), at("under", 1, 300)], area, { page: 1, y: 150 });
    expect(free.area).toEqual({ id: "ar", height: 120 - WORKSHEET_LINE_PT });
    expect(free.moves).toEqual([{ id: "under", page: 1, y: 300 - WORKSHEET_LINE_PT }]);
    // A member 6 pt below the point leaves 6 pt of blank space: the band loses 6 pt only.
    const near = removeWorksheetLineInArea(setup, regions, area, { page: 1, y: 156 });
    expect(near.area?.height).toBe(120 - 6);
    expect(near.moves.find((move) => move.id === "b")).toEqual({ id: "b", page: 1, y: 156 });
  });

  it("does nothing when a member touches the point or the band is at its minimum", () => {
    expect(removeWorksheetLineInArea(setup, regions, area, { page: 1, y: 162 }).area).toBeNull();
    const small: LineArea = { id: "ar", page: 1, y: 102, height: 24 };
    const result = removeWorksheetLineInArea(setup, [at("ar", 1, 102)], small, { page: 1, y: 126 });
    expect(result.area).toBeNull();
    expect(result.moves).toEqual([]);
  });

  it("removes the space above the point inside the band, the header and the members above counting as content", () => {
    const sized = [
      { id: "ar", page: 1, y: 102, h: 120 },
      { id: "a", page: 1, y: 132, h: 15 },
      { id: "b", page: 1, y: 192, h: 15 },
    ];
    // Point at 177: the member above ends at 147, so there are 30 pt of blank space above it.
    const result = removeWorksheetLineAboveInArea(setup, sized, area, { page: 1, y: 177 });
    expect(result.area).toEqual({ id: "ar", height: 120 - WORKSHEET_LINE_PT });
    expect(result.at).toEqual({ page: 1, y: 177 - WORKSHEET_LINE_PT });
    expect(result.moves).toEqual([{ id: "b", page: 1, y: 192 - WORKSHEET_LINE_PT }]);
    // Right under the header there is no blank space above the point.
    expect(removeWorksheetLineAboveInArea(setup, sized.slice(0, 1), area, { page: 1, y: 123 }).area).toBeNull();
  });
});

describe("line commands on a sheet with page breaks", () => {
  // Page 1 ends with a manual break at y = 400.
  const broken = { ...setup, breaks: [{ page: 1, y: 400 }] };

  it("moves the break with the content when a line is inserted above it", () => {
    const result = insertWorksheetLine(
      broken,
      [
        { id: "last", page: 1, y: 390, h: 9 },
        { id: "next", page: 2, y: 72, h: 20 },
      ],
      { page: 1, y: 300 },
    );
    expect(moved(result, "last")).toEqual({ id: "last", page: 1, y: 405 });
    // The break goes one line down with it, and page 2 still starts right after the break.
    expect(result.breaks).toEqual([{ page: 1, y: 415 }]);
    expect(moved(result, "next")).toBeUndefined();
    expect(result.crosshair).toEqual({ page: 1, y: 315 });
  });

  it("pulls the break up with the content when space is removed above it", () => {
    const result = removeWorksheetLine(
      broken,
      [
        { id: "onPage1", page: 1, y: 330, h: 20 },
        { id: "top", page: 2, y: 72, h: 30 },
      ],
      { page: 1, y: 300 },
    );
    expect(result.moves).toEqual([{ id: "onPage1", page: 1, y: 315 }]);
    expect(result.breaks).toEqual([{ page: 1, y: 385 }]);
  });

  it("is undone by removing the break", () => {
    const regions = [at("a", 1, 300), at("b", 1, 360)];
    const added = addPageBreakShift(setup, regions, { page: 1, y: 300 });
    const withBreak = after(setup, regions, added);
    expect(withBreak.regions).toEqual([at("a", 2, 72), at("b", 2, 132)]);
    const removed = removePageBreakShift(withBreak.setup, withBreak.regions, { page: 1, y: 300 });
    expect(after(withBreak.setup, withBreak.regions, removed)).toEqual({ setup: { ...setup, breaks: [] }, regions });
  });
});

describe("a row of regions side by side", () => {
  it("continues on the next page together, keeping its order and its spacing", () => {
    // A short math line beside a tall text: the text no longer fits, the math line would.
    const regions: LineRegion[] = [
      { id: "math", page: 1, y: 700, h: 12 },
      { id: "text", page: 1, y: 703, h: 60 },
      { id: "after", page: 1, y: 765, h: 6 },
    ];
    const result = insertWorksheetLine(setup, regions, { page: 1, y: 600 });
    const math = moved(result, "math")!;
    const text = moved(result, "text")!;
    const after = moved(result, "after")!;
    expect(math).toEqual({ id: "math", page: 2, y: 72 });
    expect(text).toEqual({ id: "text", page: 2, y: 75 });
    expect(after.page).toBe(2);
    expect(after.y).toBeGreaterThanOrEqual(text.y + 60);
  });

  it("lands a jumping mixed text and math row on its drawn top, never in the top margin", () => {
    // Text at top 732 (h 40, rise 0) beside math at top 730 (h 20, rise 12, stored baseline 742).
    const regions: LineRegion[] = [
      { id: "text", page: 1, y: 732, selectionY: 732, h: 40, rise: 0 },
      { id: "math", page: 1, y: 742, selectionY: 730, h: 20, rise: 12 },
    ];
    const result = insertWorksheetLine(setup, regions, { page: 1, y: 600 });
    const text = moved(result, "text")!;
    const math = moved(result, "math")!;
    expect(text.page).toBe(2);
    expect(math.page).toBe(2);
    const textTop = text.y;
    const mathTop = math.y - 12;
    // The highest box (math) lands at the top of the printable area (72 pt), never in the top margin.
    expect(Math.min(textTop, mathTop)).toBe(setup.margins.top);
    expect(mathTop).toBeGreaterThanOrEqual(setup.margins.top);
    expect(textTop).toBeGreaterThanOrEqual(setup.margins.top);
    // Relative vertical offset between text and math stays preserved (2 pt, snapped to the 3 pt grid).
    expect(Math.abs(textTop - mathTop - 2)).toBeLessThanOrEqual(1.5);
  });

  it("groups overlapping regions by drawn top even when baseline order disagrees", () => {
    // Tall math (top 700, rise 30 -> baseline 730, bottom 745) beside two stacked texts (702..717 and 720..735).
    // Baseline order is text1 (702), text2 (720), math (730), which previously split the row.
    const regions: LineRegion[] = [
      { id: "math", page: 1, y: 730, selectionY: 700, h: 45, rise: 30 },
      { id: "text1", page: 1, y: 702, selectionY: 702, h: 15, rise: 0 },
      { id: "text2", page: 1, y: 720, selectionY: 720, h: 15, rise: 0 },
      { id: "below", page: 1, y: 750, selectionY: 750, h: 15, rise: 0 },
    ];
    const result = insertWorksheetLines(setup, regions, { page: 1, y: 600 }, 2);
    // The entire overlapping row (math, text1, text2) jumps together to page 2, with below after it.
    expect(moved(result, "math")!.page).toBe(2);
    expect(moved(result, "text1")!.page).toBe(2);
    expect(moved(result, "text2")!.page).toBe(2);
    expect(moved(result, "below")!.page).toBe(2);
    const mathTop = moved(result, "math")!.y - 30;
    const text1Top = moved(result, "text1")!.y;
    const text2Top = moved(result, "text2")!.y;
    const belowTop = moved(result, "below")!.y;
    expect(mathTop).toBe(setup.margins.top);
    expect(belowTop).toBeGreaterThanOrEqual(mathTop + 45 - 1.5);
    expect(text1Top).toBeLessThan(text2Top);
  });

  it("preserves reading order and keeps overlapping rows on the same page for random mixed layouts", () => {
    // Deterministic PRNG (mulberry32).
    const rng = (seed: number) => {
      let s = seed >>> 0;
      return () => {
        s = (s + 0x6d2b79f5) >>> 0;
        let t = Math.imul(s ^ (s >>> 15), 1 | s);
        t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
        return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
      };
    };
    const next = rng(20261207);
    const randInt = (lo: number, hi: number) => lo + Math.floor(next() * (hi - lo + 1));

    type Placed = LineRegion & { x: number };
    // Rounded, so two tops that are equal are not told apart by the binary noise of a subtraction.
    const drawnTop = (r: Placed) => Math.round((r.y - (r.rise ?? 0)) * 1e6) / 1e6;
    const drawnBottom = (r: Placed) => drawnTop(r) + (r.h ?? 0);
    const readingOrder = (items: readonly Placed[]) =>
      [...items]
        .sort((a, b) => a.page - b.page || drawnTop(a) - drawnTop(b) || a.x - b.x)
        .map((r) => r.id);

    for (let trial = 0; trial < 25; trial++) {
      // Build 5..10 rows on page 1, each with 1..3 side-by-side text/math regions on the 3 pt grid.
      const regions: Placed[] = [];
      const rowGroups: string[][] = [];
      let cursorTop = 480 + randInt(0, 30) * 3;
      const rowCount = randInt(4, 8);
      for (let r = 0; r < rowCount; r++) {
        const cols = randInt(1, 3);
        const group: string[] = [];
        let maxBottom = cursorTop;
        for (let c = 0; c < cols; c++) {
          const isMath = next() < 0.5;
          const h = randInt(5, 16) * 3;
          // Use multiples of 3 for rise so grid snapping keeps exact relative tops within a row.
          const rise = isMath ? randInt(3, Math.min(10, Math.floor(h / 3))) * 3 : 0;
          const topOffset = c === 0 ? 0 : randInt(0, 2) * 3;
          const topY = cursorTop + topOffset;
          if (topY + h > setup.height - setup.margins.bottom - 3) continue;
          const id = `t${trial}_r${r}_c${c}`;
          regions.push({
            id,
            page: 1,
            x: 54 + c * 150,
            y: topY + rise,
            selectionY: topY,
            h,
            rise,
          });
          group.push(id);
          maxBottom = Math.max(maxBottom, topY + h);
        }
        if (group.length > 0) {
          rowGroups.push(group);
          cursorTop = maxBottom + randInt(1, 5) * 3;
        }
      }
      if (regions.length < 2) continue;

      const initialOrder = readingOrder(regions);
      let current = regions;
      let ends: FlowSetup = setup;
      for (let step = 0; step < 30; step++) {
        const res = insertWorksheetLine(ends, current, { page: 1, y: 120 });
        ends = { ...ends, breaks: res.breaks };
        const byId = new Map(res.moves.map((m) => [m.id, m]));
        current = current.map((region) => {
          const move = byId.get(region.id);
          if (!move) return region;
          return {
            ...region,
            page: move.page,
            y: move.y,
            selectionY: move.y - (region.rise ?? 0),
          };
        });
        // Every region stays inside the printable area (top >= area.top, bottom <= area.bottom).
        for (const region of current) {
          expect(drawnTop(region)).toBeGreaterThanOrEqual(setup.margins.top - 1e-6);
          expect(drawnBottom(region)).toBeLessThanOrEqual(BOTTOM + 1e-6);
        }
        // Reading order (page, drawn top, x) never changes.
        expect(readingOrder(current)).toEqual(initialOrder);
        // Regions that overlapped vertically before stay on the same page.
        const currentById = new Map(current.map((r) => [r.id, r]));
        for (const group of rowGroups) {
          const pages = new Set(group.map((id) => currentById.get(id)!.page));
          expect(pages.size).toBe(1);
        }
      }
    }
  });
});

describe("regions near the bottom margin", () => {
  it("never round onto the margin, where they would stop moving and be passed", () => {
    // Pushed line by line, a region nearly a page down must keep its place in the flow at every step.
    let regions: LineRegion[] = [{ id: "a", page: 1, y: 752, h: 15, rise: 11 }, { id: "b", page: 1, y: 769, h: 15, rise: 11 }, at("c", 2, 100)];
    for (let i = 0; i < 60; i++) {
      const step = insertWorksheetLine(setup, regions, { page: 1, y: 600 });
      regions = regions.map((region) => ({ ...region, ...(step.moves.find((move) => move.id === region.id) ?? {}) }));
      for (const region of regions) expect(region.y).toBeLessThanOrEqual(setup.height - setup.margins.bottom);
      const order = regions.map((region) => region.page * 1000 + region.y);
      expect(order).toEqual([...order].sort((x, y) => x - y));
    }
  });

  it("move on when an earlier rounding left them just past the bottom margin", () => {
    const result = insertWorksheetLine(setup, [{ id: "stuck", page: 1, y: 771, h: 15, rise: 11 }, at("next", 2, 72)], { page: 1, y: 600 });
    expect(moved(result, "stuck")?.page).toBe(2);
    expect(moved(result, "next")?.page).toBe(2);
  });
});

describe("the strip keeps every distance across page ends", () => {
  it("keeps two rows at their original distance once both have jumped to the next page", () => {
    let regions: LineRegion[] = [
      { id: "r1", page: 1, y: 690, h: 40 },
      { id: "r2", page: 1, y: 730, h: 30 },
      { id: "p2", page: 2, y: 72, h: 20 },
    ];
    let ends: FlowSetup = setup;
    for (let i = 0; i < 8; i++) {
      const step = insertWorksheetLine(ends, regions, { page: 1, y: 120 });
      ({ setup: ends, regions } = after(ends, regions, step));
    }
    const r1 = regions.find((r) => r.id === "r1")!;
    const r2 = regions.find((r) => r.id === "r2")!;
    expect(r1.page).toBe(2);
    expect(r2.page).toBe(2);
    expect(r2.y - r1.y).toBeCloseTo(40, 9);
  });

  it("inserting n lines and then removing n lines restores the original layout", () => {
    const initial: LineRegion[] = [
      { id: "r1", page: 1, y: 699, h: 39 },
      { id: "r2", page: 1, y: 738, h: 30 },
    ];
    let current = initial;
    let ends: FlowSetup = setup;
    for (let i = 0; i < 6; i++) {
      const step = insertWorksheetLine(ends, current, { page: 1, y: 120 });
      ({ setup: ends, regions: current } = after(ends, current, step));
    }
    for (let i = 0; i < 6; i++) {
      const step = removeWorksheetLine(ends, current, { page: 1, y: 120 });
      ({ setup: ends, regions: current } = after(ends, current, step));
    }
    expect(current).toEqual(initial);
    expect(ends.breaks).toEqual([]);
  });
});

describe("regions outside the printable area", () => {
  // A4 printable area: x from 54 to 541.28, y from 72 to 769.89.
  const outside: LineRegion[] = [
    { id: "header", page: 1, y: 30, h: 15, x: 100, w: 50 },
    { id: "footer", page: 1, y: 790, h: 15, x: 100, w: 50 },
    { id: "left", page: 1, y: 400, h: 15, x: 5, w: 40 },
    { id: "right", page: 1, y: 400, h: 15, x: 550, w: 40 },
  ];
  const body: LineRegion = { id: "body", page: 1, y: 300, h: 15, x: 54, w: 100 };

  it("never move with Enter, Delete or Backspace inside the sheet", () => {
    const regions = [...outside, body];
    const inserted = insertWorksheetLines(setup, regions, { page: 1, y: 200 }, 3);
    expect(inserted.moves).toEqual([{ id: "body", page: 1, y: 345 }]);
    const removed = removeWorksheetLine(setup, regions, { page: 1, y: 200 });
    expect(removed.moves).toEqual([{ id: "body", page: 1, y: 285 }]);
    const backspace = removeWorksheetLineAbove(setup, regions.map((region) => ({ ...region, h: region.h ?? 0 })), { page: 1, y: 420 });
    expect(backspace.moves).toEqual([]);
  });

  it("are not content the blank space is measured to", () => {
    // Below the crosshair only margin regions: there is nothing to pull up.
    expect(blankSpaceBelow(setup, outside, { page: 1, y: 200 })).toBeNull();
    // Above it, a region beside the printable area does not end the blank space.
    expect(blankSpaceAbove(setup, outside.map((region) => ({ ...region, h: region.h ?? 0 })), { page: 1, y: 450 })).toBe(450 - 72);
  });
});
