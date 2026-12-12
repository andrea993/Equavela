// The baseline of a region's first line, measured on the drawn region: the line a guide puts a math
// line and a text line on.

import { pxToPt } from "../layout/geometry";

/** The element whose first line is the region's first line: the math statement, or the first paragraph. */
function firstLine(element: HTMLElement): HTMLElement | null {
  return element.querySelector<HTMLElement>('.math [data-path=""]') ?? element.querySelector<HTMLElement>(".tx-p");
}

/**
 * The distance from the top of the region to the baseline of its first line, in points, or null
 * when the region has no first line (a plot, an image) or cannot be measured now: a text being edited
 * belongs to its editor, which must not see a foreign node. An empty inline block sits with its bottom
 * on the baseline of the line it starts, so it is put at the start of that line for one measure.
 */
export function firstLineBaseline(element: HTMLElement): number | null {
  const line = firstLine(element);
  if (!line || element.offsetHeight === 0 || line.closest('[contenteditable="true"]')) return null;
  const probe = document.createElement("span");
  probe.style.cssText = "display:inline-block;width:0;height:0;margin:0;padding:0;border:0;vertical-align:baseline";
  probe.setAttribute("aria-hidden", "true");
  line.insertBefore(probe, line.firstChild);
  try {
    const box = element.getBoundingClientRect();
    // Client rects carry the zoom; the measure is in layout px (R9), whole px like every size.
    const zoom = box.height / element.offsetHeight;
    const px = Math.round((probe.getBoundingClientRect().bottom - box.top) / zoom);
    return px >= 0 ? pxToPt(px) : null;
  } finally {
    probe.remove();
  }
}
