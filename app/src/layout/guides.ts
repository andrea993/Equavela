// Smart guides: while regions are dragged, the moved group snaps to the edges, centres and
// first-line baselines of the other regions on its page and to the margins, and the lines it
// lines up with are drawn. Everything is in page points and pure, so it is tested without a DOM.

import { pxToPt } from "./geometry";

/** How close, in CSS px on screen, a feature must come to a target for a guide to catch it. */
export const GUIDE_THRESHOLD_PX = 6;

/** The threshold in page points at a zoom: the same distance on screen at every zoom. */
export const guideThresholdPt = (zoom: number): number => pxToPt(GUIDE_THRESHOLD_PX / zoom);

/**
 * A drawn box in page points: `left` and `top` are its drawn top-left corner (a math region's rise
 * included), `baseline` the distance from `top` to the baseline of its first line, when it has one.
 */
export type GuideBox = { left: number; top: number; w: number; h: number; baseline?: number };

/** The printable area of the page in points. */
export type GuideArea = { left: number; top: number; right: number; bottom: number };

/**
 * A guide to draw. `axis: "x"` is a vertical line at x = `at` from y = `from` to `to`; `axis: "y"`
 * a horizontal line at y = `at` from x = `from` to `to`.
 */
export type GuideLine = { axis: "x" | "y"; at: number; from: number; to: number };

export type GuideInput = {
  /** The moved group's drawn bounding box at the position the pointer proposes. */
  moving: GuideBox;
  /** The other regions drawn on the page the group lands on (never the moved ones). */
  targets: readonly GuideBox[];
  area: GuideArea;
  /** In points (`guideThresholdPt`). */
  threshold: number;
  /** Guides also act outside the printable area. */
  outsideMargins?: boolean;
  /** The group cannot move sideways (a full-width text block): only horizontal guides. */
  lockX?: boolean;
};

export type GuideSnap = {
  /** What to add to the proposed position. */
  dx: number;
  dy: number;
  /** Whether a guide caught the group on that axis. */
  guidedX: boolean;
  guidedY: boolean;
  lines: GuideLine[];
};

const NONE: GuideSnap = { dx: 0, dy: 0, guidedX: false, guidedY: false, lines: [] };

// Edges match edges, centres match centres, baselines match baselines. On a tie the lower rank
// wins: a baseline before an edge, an edge before a centre.
type Kind = "baseline" | "edge" | "centre";
const RANK: Record<Kind, number> = { baseline: 0, edge: 1, centre: 2 };

/** A line a feature can meet, with the extent of what it belongs to along the other axis. */
type Target = { kind: Kind; at: number; from: number; to: number };
type Feature = { kind: Kind; at: number };

/** Positions equal within this, points, are the same line. */
const SAME = 1e-3;

function featuresX(box: GuideBox): Feature[] {
  return [
    { kind: "edge", at: box.left },
    { kind: "edge", at: box.left + box.w },
    { kind: "centre", at: box.left + box.w / 2 },
  ];
}

function featuresY(box: GuideBox): Feature[] {
  const features: Feature[] = [
    { kind: "edge", at: box.top },
    { kind: "edge", at: box.top + box.h },
    { kind: "centre", at: box.top + box.h / 2 },
  ];
  if (box.baseline !== undefined) features.push({ kind: "baseline", at: box.top + box.baseline });
  return features;
}

function targetsX(boxes: readonly GuideBox[], area: GuideArea): Target[] {
  const span = (box: GuideBox) => ({ from: box.top, to: box.top + box.h });
  const targets = boxes.flatMap((box) => featuresX(box).map((feature) => ({ ...feature, ...span(box) })));
  const whole = { from: area.top, to: area.bottom };
  targets.push(
    { kind: "edge", at: area.left, ...whole },
    { kind: "edge", at: area.right, ...whole },
    { kind: "centre", at: (area.left + area.right) / 2, ...whole },
  );
  return targets;
}

function targetsY(boxes: readonly GuideBox[], area: GuideArea): Target[] {
  const span = (box: GuideBox) => ({ from: box.left, to: box.left + box.w });
  const targets = boxes.flatMap((box) => featuresY(box).map((feature) => ({ ...feature, ...span(box) })));
  const whole = { from: area.left, to: area.right };
  targets.push(
    { kind: "edge", at: area.top, ...whole },
    { kind: "centre", at: (area.top + area.bottom) / 2, ...whole },
  );
  return targets;
}

/** The shift that brings the best feature onto its target, or null when none is within `threshold`. */
function bestShift(features: Feature[], targets: Target[], threshold: number): number | null {
  let best: { distance: number; rank: number; shift: number } | null = null;
  for (const feature of features) {
    for (const target of targets) {
      if (target.kind !== feature.kind) continue;
      const shift = target.at - feature.at;
      const distance = Math.abs(shift);
      if (distance > threshold + SAME) continue;
      const rank = RANK[feature.kind];
      if (!best || distance < best.distance - SAME || (Math.abs(distance - best.distance) <= SAME && rank < best.rank)) {
        best = { distance, rank, shift };
      }
    }
  }
  return best ? best.shift : null;
}

/**
 * One line per position where a feature of the placed box meets targets of its kind. When an edge
 * lines up, only the edges are drawn: a centre or a baseline that lines up too (two regions of the
 * same height on one line) adds nothing the edges do not already show.
 */
function linesFor(axis: "x" | "y", features: Feature[], targets: Target[], from: number, to: number): GuideLine[] {
  const meets = (feature: Feature) => targets.some((target) => target.kind === feature.kind && Math.abs(target.at - feature.at) <= SAME);
  const edges = features.filter((feature) => feature.kind === "edge" && meets(feature));
  const lines: GuideLine[] = [];
  for (const feature of edges.length > 0 ? edges : features) {
    const met = targets.filter((target) => target.kind === feature.kind && Math.abs(target.at - feature.at) <= SAME);
    if (met.length === 0 || lines.some((line) => Math.abs(line.at - feature.at) <= SAME)) continue;
    lines.push({
      axis,
      at: feature.at,
      from: Math.min(from, ...met.map((target) => target.from)),
      to: Math.max(to, ...met.map((target) => target.to)),
    });
  }
  return lines;
}

/** Whether the box lies inside the area, allowing the threshold so a margin guide can catch it. */
function inside(box: GuideBox, area: GuideArea, threshold: number): boolean {
  return (
    box.left >= area.left - threshold - SAME &&
    box.top >= area.top - threshold - SAME &&
    box.left + box.w <= area.right + threshold + SAME &&
    box.top + box.h <= area.bottom + threshold + SAME
  );
}

/**
 * Snaps the moved group to the guides it comes near. Each axis is decided on its own: the nearest
 * target of the same kind as a feature wins, a tie goes to the baseline, then the edge, then the
 * centre. Outside the printable area nothing snaps unless `outsideMargins` is set.
 */
export function snapToGuides({ moving, targets, area, threshold, outsideMargins = false, lockX = false }: GuideInput): GuideSnap {
  if (!outsideMargins && !inside(moving, area, threshold)) return NONE;
  const xTargets = targetsX(targets, area);
  const yTargets = targetsY(targets, area);
  const shiftX = lockX ? null : bestShift(featuresX(moving), xTargets, threshold);
  const shiftY = bestShift(featuresY(moving), yTargets, threshold);
  if (shiftX === null && shiftY === null) return NONE;
  const dx = shiftX ?? 0;
  const dy = shiftY ?? 0;
  const placed = { ...moving, left: moving.left + dx, top: moving.top + dy };
  const lines = [
    ...(shiftX === null ? [] : linesFor("x", featuresX(placed), xTargets, placed.top, placed.top + placed.h)),
    ...(shiftY === null ? [] : linesFor("y", featuresY(placed), yTargets, placed.left, placed.left + placed.w)),
  ];
  return { dx, dy, guidedX: shiftX !== null, guidedY: shiftY !== null, lines };
}
