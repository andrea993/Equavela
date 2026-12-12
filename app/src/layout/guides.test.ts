import { describe, expect, it } from "vitest";
import { snapToStep } from "./geometry";
import { guideThresholdPt, snapToGuides, type GuideArea, type GuideBox } from "./guides";

const area: GuideArea = { left: 54, top: 72, right: 541.28, bottom: 769.89 };
const box = (left: number, top: number, w: number, h: number, baseline?: number): GuideBox => ({
  left,
  top,
  w,
  h,
  ...(baseline === undefined ? {} : { baseline }),
});
const threshold = guideThresholdPt(1);

describe("the guide threshold", () => {
  it("is 6 CSS px on screen at every zoom", () => {
    expect(guideThresholdPt(1)).toBeCloseTo(4.5);
    expect(guideThresholdPt(2)).toBeCloseTo(2.25);
    expect(guideThresholdPt(0.5)).toBeCloseTo(9);
  });
  it("rounds guided origins to the 0.75 pt step", () => {
    expect(snapToStep(56.69)).toBe(57);
    expect(snapToStep(100.3)).toBe(100.5);
    expect(snapToStep(-0.1)).toBe(0);
  });
});

describe("snapping to guides", () => {
  const other = box(120, 300, 90, 30, 21);

  it("aligns the left edge with the left edge of another region and draws the line between them", () => {
    const snap = snapToGuides({ moving: box(123, 400, 60, 20), targets: [other], area, threshold });
    expect(snap.dx).toBeCloseTo(-3);
    expect(snap.guidedX).toBe(true);
    expect(snap.lines).toContainEqual({ axis: "x", at: 120, from: 300, to: 420 });
  });

  it("aligns the right edge", () => {
    const snap = snapToGuides({ moving: box(152, 400, 60, 20), targets: [other], area, threshold });
    expect(snap.dx).toBeCloseTo(-2);
    expect(snap.lines.map((line) => line.at)).toContain(210);
  });

  it("aligns a left edge with a right edge, to place a region beside another", () => {
    const snap = snapToGuides({ moving: box(212, 380, 40, 20), targets: [other], area, threshold });
    expect(snap.dx).toBeCloseTo(-2);
  });

  it("aligns the horizontal centres", () => {
    const snap = snapToGuides({ moving: box(147, 400, 30, 20), targets: [other], area, threshold });
    expect(snap.dx).toBeCloseTo(3);
    expect(snap.lines).toContainEqual({ axis: "x", at: 165, from: 300, to: 420 });
  });

  it("never matches a centre with an edge", () => {
    // The centre of the moved box (161) is near nothing but the left edge 160 of a region.
    const snap = snapToGuides({ moving: box(301, 600, 20, 20), targets: [box(160, 300, 20, 20)], area, threshold });
    expect(snap.guidedX).toBe(false);
  });

  it("puts the first-line baselines of two regions on one line", () => {
    // Baseline of the other region at 321; the moved one's at 398 + 25 = 423 is far, at 298 + 25 = 323 near.
    const snap = snapToGuides({ moving: box(400, 298, 80, 40, 25), targets: [other], area, threshold });
    expect(snap.dy).toBeCloseTo(-2);
    expect(snap.lines).toContainEqual({ axis: "y", at: 321, from: 120, to: 480 });
  });

  it("prefers a baseline to a top edge at the same distance", () => {
    // Top edge 302 is 2 from the other's top 300; baseline 302 + 17 = 319 is 2 from its baseline 321.
    const snap = snapToGuides({ moving: box(400, 302, 80, 40, 17), targets: [other], area, threshold });
    expect(snap.dy).toBeCloseTo(2);
    expect(snap.lines.some((line) => line.axis === "y" && line.at === 321)).toBe(true);
  });

  it("draws only the top and the bottom edge for regions of the same height on one line", () => {
    // Same height and baseline: top, centre, baseline and bottom all line up; two lines are drawn.
    const snap = snapToGuides({ moving: box(300, 301, 40, 30, 21), targets: [other], area, threshold });
    expect(snap.dy).toBeCloseTo(-1);
    expect(snap.lines.filter((line) => line.axis === "y").map((line) => line.at).sort((a, b) => a - b)).toEqual([300, 330]);
  });

  it("draws the baseline alone when only the baselines line up", () => {
    const snap = snapToGuides({ moving: box(400, 298, 80, 40, 25), targets: [other], area, threshold });
    expect(snap.lines.filter((line) => line.axis === "y").map((line) => line.at)).toEqual([321]);
  });

  it("prefers the nearest target", () => {
    const snap = snapToGuides({ moving: box(118, 400, 60, 20), targets: [other, box(117, 500, 10, 10)], area, threshold });
    expect(snap.dx).toBeCloseTo(-1);
  });

  it("prefers an edge to a centre at the same distance", () => {
    // Left edge 122 is 2 from 120; centre 122 + 43 / 2 = 143.5 is 2 from the centre 145.5 of a third region.
    const third = box(140, 600, 11, 10);
    const snap = snapToGuides({ moving: box(122, 400, 43, 20), targets: [other, third], area, threshold });
    expect(snap.dx).toBeCloseTo(-2);
  });

  it("snaps both axes at once", () => {
    const snap = snapToGuides({ moving: box(121, 332, 40, 20), targets: [other], area, threshold });
    expect(snap.dx).toBeCloseTo(-1);
    expect(snap.dy).toBeCloseTo(-2);
    expect(snap.guidedX && snap.guidedY).toBe(true);
  });

  it("only aligns vertically a group that cannot move sideways", () => {
    const snap = snapToGuides({ moving: box(121, 332, 40, 20), targets: [other], area, threshold, lockX: true });
    expect(snap.guidedX).toBe(false);
    expect(snap.dx).toBe(0);
    expect(snap.dy).toBeCloseTo(-2);
  });

  it("leaves the group alone when nothing is within the threshold", () => {
    expect(snapToGuides({ moving: box(300, 500, 40, 20), targets: [other], area, threshold })).toEqual({
      dx: 0,
      dy: 0,
      guidedX: false,
      guidedY: false,
      lines: [],
    });
  });

  it("uses a threshold that shrinks with the zoom", () => {
    const moving = box(124, 500, 40, 20);
    expect(snapToGuides({ moving, targets: [other], area, threshold: guideThresholdPt(1) }).guidedX).toBe(true);
    expect(snapToGuides({ moving, targets: [other], area, threshold: guideThresholdPt(2) }).guidedX).toBe(false);
    expect(snapToGuides({ moving: box(128, 500, 40, 20), targets: [other], area, threshold: guideThresholdPt(0.5) }).guidedX).toBe(true);
  });
});

describe("margin guides", () => {
  it("aligns with the left margin, even from just outside it, and draws the line over the printable area", () => {
    const snap = snapToGuides({ moving: box(52, 400, 60, 20), targets: [], area, threshold });
    expect(snap.dx).toBeCloseTo(2);
    expect(snap.lines).toContainEqual({ axis: "x", at: 54, from: 72, to: 769.89 });
  });

  it("aligns with the right and the top margins and the centre of the printable area", () => {
    expect(snapToGuides({ moving: box(480, 400, 60, 20), targets: [], area, threshold }).dx).toBeCloseTo(1.28);
    expect(snapToGuides({ moving: box(300, 74, 60, 20), targets: [], area, threshold }).dy).toBeCloseTo(-2);
    const centre = (area.left + area.right) / 2;
    expect(snapToGuides({ moving: box(centre - 31, 400, 60, 20), targets: [], area, threshold }).dx).toBeCloseTo(1);
  });

  it("has no bottom margin guide", () => {
    expect(snapToGuides({ moving: box(300, 748, 60, 20), targets: [], area, threshold }).guidedY).toBe(false);
  });

  it("is off outside the margins unless asked", () => {
    const moving = box(10, 400, 60, 20);
    const targets = [box(12, 100, 30, 30)];
    expect(snapToGuides({ moving, targets, area, threshold }).guidedX).toBe(false);
    expect(snapToGuides({ moving, targets, area, threshold, outsideMargins: true }).dx).toBeCloseTo(2);
  });
});
