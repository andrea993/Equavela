// the specification : the full path of a document tab and its context menu.
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { DocumentTabs } from "./Chrome";
import type { DocState, FileTab } from "../workbench/useWorkbench";

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

const doc = (id: string, root: string) => ({ id, root, name: root.split("/").pop(), modified: false }) as unknown as DocState & { modified: boolean };
const file = { id: "/work/p/julia/src/P.jl", path: "julia/src/P.jl", kind: "text", text: "", saved: "", version: "1" } as FileTab;

function tabs(handlers: Partial<Parameters<typeof DocumentTabs>[0]> = {}) {
  return render(
    <DocumentTabs
      docs={[doc("a", "/work/calcs/beam.eqv"), doc("b", "Untitled-1")]}
      activeId="a"
      onActivate={vi.fn()}
      onClose={vi.fn()}
      files={[file]}
      {...handlers}
    />,
  );
}

it("shows the full path after resting on a tab, and says when there is no file", () => {
  vi.useFakeTimers();
  tabs();
  const saved = screen.getAllByRole("tab")[0];
  fireEvent.pointerEnter(saved);
  expect(screen.queryByRole("tooltip")).toBeNull();
  act(() => vi.advanceTimersByTime(400));
  expect(screen.getByRole("tooltip").textContent).toBe("/work/calcs/beam.eqv");
  fireEvent.pointerLeave(saved);
  expect(screen.queryByRole("tooltip")).toBeNull();
  fireEvent.pointerEnter(screen.getAllByRole("tab")[1]);
  act(() => vi.advanceTimersByTime(400));
  expect(screen.getByRole("tooltip").textContent).toBe("Not saved yet: this worksheet has no file");
  fireEvent.pointerEnter(screen.getAllByRole("tab")[2]);
  act(() => vi.advanceTimersByTime(400));
  expect(screen.getByRole("tooltip").textContent).toBe("/work/p/julia/src/P.jl");
});

it("offers Show in folder, Copy path and Close on a right click", () => {
  const onReveal = vi.fn();
  const onCopyPath = vi.fn();
  const onClose = vi.fn();
  tabs({ onReveal, onCopyPath, onClose });
  fireEvent.contextMenu(screen.getAllByRole("tab")[0]);
  fireEvent.click(screen.getByRole("menuitem", { name: "Show in folder" }));
  expect(onReveal).toHaveBeenCalledWith("/work/calcs/beam.eqv");
  fireEvent.contextMenu(screen.getAllByRole("tab")[0]);
  fireEvent.click(screen.getByRole("menuitem", { name: "Copy path" }));
  expect(onCopyPath).toHaveBeenCalledWith("/work/calcs/beam.eqv");
  fireEvent.contextMenu(screen.getAllByRole("tab")[0]);
  fireEvent.click(screen.getByRole("menuitem", { name: "Close" }));
  expect(onClose).toHaveBeenCalledWith("a");
  // An untitled worksheet has nothing to show or copy.
  fireEvent.contextMenu(screen.getAllByRole("tab")[1]);
  expect((screen.getByRole("menuitem", { name: "Show in folder" }) as HTMLButtonElement).getAttribute("aria-disabled") === "true"
    || (screen.getByRole("menuitem", { name: "Show in folder" }) as HTMLButtonElement).disabled).toBe(true);
});

it("offers Move to New Window on a worksheet tab, not on a file tab, and not for a window's only worksheet", () => {
  const onMoveToNewWindow = vi.fn();
  tabs({ onMoveToNewWindow });
  fireEvent.contextMenu(screen.getAllByRole("tab")[1]);
  fireEvent.click(screen.getByRole("menuitem", { name: "Move to New Window" }));
  expect(onMoveToNewWindow).toHaveBeenCalledWith("b");
  fireEvent.contextMenu(screen.getAllByRole("tab")[2]);
  expect(screen.queryByRole("menuitem", { name: "Move to New Window" })).toBeNull();
  cleanup();
  render(<DocumentTabs docs={[doc("a", "/work/calcs/beam.eqv")]} activeId="a" onActivate={vi.fn()} onClose={vi.fn()} onMoveToNewWindow={onMoveToNewWindow} />);
  fireEvent.contextMenu(screen.getByRole("tab"));
  expect((screen.getByRole("menuitem", { name: "Move to New Window" }) as HTMLButtonElement).disabled).toBe(true);
});

it("a worksheet tab released outside the window moves to a new window; inside, it does not", () => {
  const onMoveToNewWindow = vi.fn();
  tabs({ onMoveToNewWindow });
  const tab = screen.getAllByRole("tab")[0];
  fireEvent.pointerDown(tab, { button: 0, pointerId: 1, clientX: 20, clientY: 10 });
  fireEvent.pointerUp(tab, { button: 0, pointerId: 1, clientX: 40, clientY: 12 });
  expect(onMoveToNewWindow).not.toHaveBeenCalled();
  fireEvent.pointerDown(tab, { button: 0, pointerId: 1, clientX: 20, clientY: 10 });
  fireEvent.pointerUp(tab, { button: 0, pointerId: 1, clientX: 20, clientY: -40 });
  expect(onMoveToNewWindow).toHaveBeenCalledWith("a");
});
