// Each trace can have its own x: Shift+Enter in the x expression goes on to the x of the next
// trace, adding the trace when there is none.

import { act, cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { toEditing, type Node } from "../editor/tree";
import type { PlotAxis, PlotSpec } from "../equavelaApi";
import { makeTrace, type PlotFrame } from "./frame";

vi.mock("./plotlyBundle", () => ({ default: { react: vi.fn(async () => undefined), purge: vi.fn() } }));

import { PlotContext, type PlotEnv } from "./PlotContext";
import { PlotView } from "./PlotView";

afterEach(cleanup);

const axis: PlotAxis = { scale: "linear", unit: null, min: null, max: null, show_grid: true, title: "" };
const trace = (id: string, x: string, y: string) => ({ id, x, y, presentation: "line" as const, show_in_legend: false });
const spec = (traces: PlotSpec["traces"]): PlotSpec => ({ version: 1, type: "xy", size: [420, 260], axes: { x: axis, y: axis }, traces });

const name = (text: string): Node => ({
  type: "ExprRegion",
  expr: { type: "Ident", name: { segments: [{ text: text || "□", subscript: false }], label: null } },
});

function mount(plot: PlotSpec) {
  const saved: PlotSpec[] = [];
  const env: PlotEnv = {
    revision: 0,
    load: async (): Promise<PlotFrame> => ({
      region_id: "p", state: "ready", error: null, implicit_x: false, limits: [], limit_errors: [], units: [], unit_errors: [],
      traces: plot.traces.map((t) => makeTrace(t.id, [0, 1], [0, 1])),
    }),
    save: (_id, next) => saved.push(next),
    toTree: async (text) => toEditing(name(text)),
    toText: async () => "X_cu",
    selectedTrace: () => null,
    view: () => undefined,
    selectTrace: () => undefined,
    selectRegion: () => undefined,
  };
  const view = render(
    <PlotContext.Provider value={env}>
      <PlotView region={{ id: "p", page: 1, x: 0, y: 0, enabled: true, kind: "plot", plot }} size={null} selected />
    </PlotContext.Provider>,
  );
  return { ...view, saved };
}

const xSlots = (container: HTMLElement) => Array.from(container.querySelectorAll<HTMLElement>('.plot-slots.x .expressions [data-testid="plot-slot"]'));

async function shiftEnter(slot: HTMLElement) {
  const math = await waitFor(() => {
    const found = slot.querySelector<HTMLElement>('[data-testid="inline-math"]');
    expect(found).not.toBeNull();
    return found!;
  });
  await act(async () => {
    math.focus();
    fireEvent.focus(math);
    fireEvent.keyDown(math, { key: "Enter", code: "Enter", shiftKey: true });
    await new Promise((resolve) => setTimeout(resolve, 10));
  });
}

it("opens the x of the second trace when both share one x", async () => {
  const { container, saved } = mount(spec([trace("trace-1", "X_cu", "Y_cu"), trace("trace-2", "X_cu", "Y_cu1")]));
  await waitFor(() => expect(xSlots(container)).toHaveLength(1));
  await shiftEnter(xSlots(container)[0]);
  // One x slot per trace now, so the second circle can get X_cu1.
  await waitFor(() => expect(xSlots(container)).toHaveLength(2));
  expect(xSlots(container)[1].getAttribute("data-trace-id")).toBe("trace-2");
  // Nothing was added: the plot keeps its two traces.
  expect(saved.every((next) => next.traces.length === 2)).toBe(true);
});

it("adds a trace with its own empty x after the last one", async () => {
  const { container, saved } = mount(spec([trace("trace-1", "X_cu", "Y_cu")]));
  await waitFor(() => expect(xSlots(container)).toHaveLength(1));
  await shiftEnter(xSlots(container)[0]);
  const last = saved.at(-1)!;
  expect(last.traces).toHaveLength(2);
  expect(last.traces[0].x).toBe("X_cu");
  expect(last.traces[1].x).toBe("");
});

it("the one x under the plot is the x of every trace", async () => {
  const { container, saved } = mount(spec([trace("trace-1", "X", "Y_cu"), trace("trace-2", "X", "Y_cu1")]));
  await waitFor(() => expect(xSlots(container)).toHaveLength(1));
  const math = await waitFor(() => {
    const found = xSlots(container)[0].querySelector<HTMLElement>('[data-testid="inline-math"]');
    expect(found).not.toBeNull();
    return found!;
  });
  await act(async () => {
    math.focus();
    fireEvent.focus(math);
    fireEvent.keyDown(math, { key: "1", code: "Digit1" });
    fireEvent.keyDown(math, { key: "Enter", code: "Enter" });
    await new Promise((resolve) => setTimeout(resolve, 10));
  });
  await waitFor(() => expect(saved.at(-1)?.traces.map((t) => t.x)).toEqual(["X_cu", "X_cu"]));
});
