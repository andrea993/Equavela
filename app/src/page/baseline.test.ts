import { afterEach, describe, expect, it, vi } from "vitest";
import { firstLineBaseline } from "./baseline";

afterEach(() => {
  vi.restoreAllMocks();
  document.body.innerHTML = "";
});

/**
 * A region drawn at `zoom` whose layout height is 40 px, with its top at client y 100. The probe's
 * bottom lands `baselinePx` layout px below the top.
 */
function region(html: string, zoom: number, baselinePx: number): HTMLElement {
  document.body.innerHTML = `<div class="region">${html}</div>`;
  const element = document.body.firstElementChild as HTMLElement;
  Object.defineProperty(element, "offsetHeight", { value: 40 });
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
    const rect = (top: number, height: number) => ({ top, bottom: top + height, height, left: 0, right: 0, width: 0, x: 0, y: top, toJSON: () => ({}) });
    if (this === element) return rect(100, 40 * zoom) as DOMRect;
    if (this.getAttribute("aria-hidden") === "true") return rect(100 + baselinePx * zoom, 0) as DOMRect;
    return rect(0, 0) as DOMRect;
  });
  return element;
}

describe("the first-line baseline", () => {
  it("is measured on the math statement, in points, the same at every zoom", () => {
    for (const zoom of [0.5, 1, 1.25, 2]) {
      expect(firstLineBaseline(region('<span class="math"><span data-path="">a := 1</span></span>', zoom, 16))).toBe(12);
    }
  });

  it("is measured on the first paragraph of a text", () => {
    expect(firstLineBaseline(region('<div class="tx-root"><p class="tx-p">One</p><p class="tx-p">Two</p></div>', 1, 12))).toBe(9);
  });

  it("removes the probe after measuring", () => {
    const element = region('<p class="tx-p">One</p>', 1, 12);
    firstLineBaseline(element);
    expect(element.innerHTML).toBe('<p class="tx-p">One</p>');
  });

  it("is absent for a region without a first line and for a text being edited", () => {
    expect(firstLineBaseline(region("<svg></svg>", 1, 12))).toBeNull();
    expect(firstLineBaseline(region('<div contenteditable="true"><p class="tx-p">One</p></div>', 1, 12))).toBeNull();
  });
});
