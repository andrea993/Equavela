import { useRef } from "react";
import { cleanup, render } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import ProblemMarks, { type Mark } from "./ProblemMarks";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const MARKS: Mark[] = [
  { span: { start: 0, end: 1 }, kind: "error", message: "a is undefined" },
  { span: { start: 2, end: 3 }, kind: "warning", message: "units differ" },
];

function Formula() {
  const ref = useRef<HTMLDivElement>(null);
  return (
    <div ref={ref}>
      <span data-span="0-1">a</span>
      <span data-span="2-3">b</span>
      <ProblemMarks container={ref} marks={MARKS} dependency={null} />
    </div>
  );
}

it("prints the mark of an error and keeps the mark of a warning on the screen", () => {
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 10, 10));
  Element.prototype.getClientRects = () => [new DOMRect(0, 0, 10, 10)] as unknown as DOMRectList;
  const { container } = render(<Formula />);
  const error = container.querySelector("polyline.error");
  const warning = container.querySelector("polyline.warning");
  expect(error).not.toBeNull();
  expect(error?.closest(".no-print")).toBeNull();
  expect(warning?.closest(".no-print")).not.toBeNull();
});
