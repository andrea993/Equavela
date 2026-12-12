// Smart guides while regions are dragged: the moved region snaps to the edges of the regions on its
// page, the guide lines show during the drag and never print, and Ctrl held during the drag turns
// them off.

import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import App from "../App";
import { createMockBackend } from "../mock/mockBackend";
import { ptToPx } from "../layout/geometry";
import type { ViewRegion } from "../equavelaApi";
import { S } from "../strings";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const region = (id: string) => document.querySelector<HTMLElement>(`[data-region-id="${id}"]`);

const block = (id: string, x: number, y: number, w: number, h: number): ViewRegion => ({
  id,
  page: 3,
  x,
  y,
  enabled: true,
  kind: "julia",
  block: { playing: false, size: [w, h], using: [], imports: [], code: null, defines: [] },
});

// The target is 90 x 30 pt at (120, 300); the moved block 60 x 20 pt at (300, 500), both on page 3,
// away from the demo's regions.
const SIZES = new Map([
  ["target", [90, 30]],
  ["moved", [60, 20]],
]);

beforeEach(() => {
  vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockImplementation(function (this: HTMLElement) {
    return ptToPx(SIZES.get(this.dataset.regionId ?? "")?.[0] ?? 0);
  });
  vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockImplementation(function (this: HTMLElement) {
    return ptToPx(SIZES.get(this.dataset.regionId ?? "")?.[1] ?? 0);
  });
});

async function open(guides = { enabled: true, outsideMargins: false }, regions = [block("target", 120, 300, 90, 30), block("moved", 300, 500, 60, 20)]) {
  const backend = createMockBackend({ fast: true, extraRegions: regions });
  await backend.setSettings({ ...(await backend.getSettings()), guides });
  render(<App backend={backend} />);
  await waitFor(() => expect(region("moved")).not.toBeNull());
  return backend;
}

/** Drags the moved block by `dxPt` points to the right, with Ctrl pressed after the start when `ctrl`. */
async function drag(dxPt: number, ctrl = false) {
  const start = { x: 400, y: 400 };
  const end = { x: start.x + ptToPx(dxPt), y: start.y };
  fireEvent.pointerDown(region("moved")!, { button: 0, clientX: start.x, clientY: start.y });
  await act(async () => void fireEvent.pointerMove(window, { clientX: start.x - 10, clientY: start.y, buttons: 1 }));
  await act(async () => void fireEvent.pointerMove(window, { clientX: end.x, clientY: end.y, buttons: 1, ctrlKey: ctrl }));
  const lines = [...document.querySelectorAll("[data-testid=guides] line")].map((line) => Number(line.getAttribute("x1")));
  const guides = document.querySelector("[data-testid=guides]");
  await act(async () => void fireEvent.pointerUp(window, { button: 0, clientX: end.x, clientY: end.y, ctrlKey: ctrl }));
  return { lines, guides };
}

describe("smart guides", () => {
  it("snap the left edge of a dragged region to the left edge of another on its page", async () => {
    const backend = await open();
    // 300 - 179 = 121 pt: one point from the target's left edge at 120.
    const { lines, guides } = await drag(-179);
    expect(guides?.classList.contains("no-print")).toBe(true);
    expect(lines).toContain(ptToPx(120));
    await waitFor(async () => {
      const view = await backend.getView("mock1");
      expect(view.regions.find((r) => r.id === "moved")?.x).toBe(120);
    });
    expect(document.querySelector("[data-testid=guides]")).toBeNull();
  });

  it("place a region on the 0.75 pt step when the guide is off the 3 pt grid", async () => {
    // The target's right edge at 120 + 90.75 = 210.75 is not on the grid: the left edge meets it.
    SIZES.set("target", [90.75, 30]);
    try {
      const backend = await open();
      const { lines } = await drag(-88);
      expect(lines).toContain(ptToPx(210.75));
      await waitFor(async () => {
        const view = await backend.getView("mock1");
        expect(view.regions.find((r) => r.id === "moved")?.x).toBe(210.75);
      });
    } finally {
      SIZES.set("target", [90, 30]);
    }
  });

  it("stay off while Ctrl is held during the drag, so the drop snaps to the grid", async () => {
    const backend = await open();
    // 300 - 178 = 122 pt: the guide at 120 would catch it; the grid puts it at 123.
    const { guides } = await drag(-178, true);
    expect(guides).toBeNull();
    await waitFor(async () => {
      const view = await backend.getView("mock1");
      expect(view.regions.find((r) => r.id === "moved")?.x).toBe(123);
    });
  });

  it("stay off when the program setting turns them off", async () => {
    const backend = await open({ enabled: false, outsideMargins: false });
    const { guides } = await drag(-178);
    expect(guides).toBeNull();
    await waitFor(async () => {
      const view = await backend.getView("mock1");
      expect(view.regions.find((r) => r.id === "moved")?.x).toBe(123);
    });
  });

  it("show the drop place on a coarse grid while dragging, and drop there", async () => {
    const backend = await open();
    fireEvent.click(screen.getByRole("tab", { name: "Insert" }));
    fireEvent.click(screen.getByRole("button", { name: S.ribbon.commands.pageSetup }));
    const dialog = await screen.findByRole("dialog", { name: S.pageSetup.title });
    fireEvent.change(within(dialog).getByTestId("ps-grid-step"), { target: { value: "72" } });
    await act(async () => void fireEvent.click(within(dialog).getByTestId("ps-apply")));
    await waitFor(async () => expect((await backend.getView("mock1")).page.grid?.step).toBe(72));
    // From (300, 500) by 20 pt: the grid from (54, 72) every 72 pt puts it at (342, 504), shown at once.
    fireEvent.pointerDown(region("moved")!, { button: 0, clientX: 400, clientY: 400 });
    await act(async () => void fireEvent.pointerMove(window, { clientX: 390, clientY: 400, buttons: 1 }));
    await act(async () => void fireEvent.pointerMove(window, { clientX: 400 + ptToPx(20), clientY: 400, buttons: 1 }));
    // The offset is drawn in whole CSS px.
    expect(region("moved")!.style.transform).toBe(`translate(${Math.round(ptToPx(42))}px, ${Math.round(ptToPx(4))}px)`);
    await act(async () => void fireEvent.pointerUp(window, { button: 0, clientX: 400 + ptToPx(20), clientY: 400 }));
    await waitFor(async () => {
      const moved = (await backend.getView("mock1")).regions.find((r) => r.id === "moved");
      expect([moved?.x, moved?.y]).toEqual([342, 504]);
    });
  });

  it("act in the draft view too", async () => {
    SIZES.set("target", [90.75, 30]);
    try {
      const backend = await open();
      fireEvent.click(screen.getByRole("tab", { name: "View" }));
      fireEvent.click(screen.getByRole("button", { name: S.ribbon.commands.draftView }));
      await waitFor(() => expect(document.querySelector(".worksheet-area.draft")).not.toBeNull());
      const { lines } = await drag(-88);
      expect(lines).toContain(ptToPx(210.75));
      await waitFor(async () => {
        const view = await backend.getView("mock1");
        expect(view.regions.find((r) => r.id === "moved")?.x).toBe(210.75);
      });
    } finally {
      SIZES.set("target", [90, 30]);
    }
  });

  it("act beyond the paper in the draft view only with the setting for outside the margins", async () => {
    // Beyond the right edge of the paper (595.28 pt): the target at 699, the moved block dropped 2 pt off it.
    const regions = [block("target", 699, 300, 90, 30), block("moved", 880, 500, 60, 20)];
    for (const outsideMargins of [false, true]) {
      const backend = await open({ enabled: true, outsideMargins }, regions);
      fireEvent.click(screen.getByRole("tab", { name: "View" }));
      fireEvent.click(screen.getByRole("button", { name: S.ribbon.commands.draftView }));
      await waitFor(() => expect(document.querySelector(".worksheet-area.draft")).not.toBeNull());
      const { guides } = await drag(-179);
      expect(guides !== null).toBe(outsideMargins);
      await waitFor(async () => {
        const view = await backend.getView("mock1");
        // With the guide on the target's left edge at 699; without it, on the 3 pt grid at 702.
        expect(view.regions.find((r) => r.id === "moved")?.x).toBe(outsideMargins ? 699 : 702);
      });
      cleanup();
    }
  });
});
