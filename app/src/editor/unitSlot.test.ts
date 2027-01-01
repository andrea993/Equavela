import { describe, expect, it } from "vitest";
import { handleKey } from "./controller";
import { initialState, type EditorState } from "./model";
import { get, sexpr, toEditing, toWire, withUnitSlot } from "./tree";

const key = (s: EditorState, k: string) => handleKey(s, { key: k, code: k.length > 1 ? k : "" }).state;
const keys = (s: EditorState, text: string) => [...text].reduce(key, s);

describe("the unit slot after the result of an evaluation", () => {
  it("is offered empty and stored as no unit", () => {
    const s = keys(initialState(), "x=");
    expect(get(s.root, [1]).type).toBe("Placeholder");
    expect(toWire(s.root)).toMatchObject({ type: "Evaluate", unit: null });
  });

  it("is reached with the right arrow, and what is typed there is the unit", () => {
    const s = keys(key(keys(initialState(), "v="), "ArrowRight"), "km");
    expect(sexpr(s.root)).toBe("(= v km)");
    expect(toWire(s.root)).toMatchObject({ type: "Evaluate", unit: { type: "Ident" } });
  });

  it("also follows a definition shown with its value", () => {
    const s = keys(initialState(), "a:1=");
    expect(toWire(s.root)).toMatchObject({ type: "Define", tail: { type: "Eval", unit: null } });
    const slot = s.root.tail as { unit: { type: string } };
    expect(slot.unit.type).toBe("Placeholder");
  });

  it("is added to a stored evaluation when it is opened for editing", () => {
    const stored = toEditing({ type: "Evaluate", expr: { type: "Ident", name: { segments: [{ text: "x", subscript: false }], label: null } }, unit: null });
    expect(get(withUnitSlot(stored), [1]).type).toBe("Placeholder");
  });
});

describe("the equal sign after an arrow", () => {
  const symbolic = () => handleKey(keys(initialState(), "b:x"), { key: ".", code: "Period", ctrlKey: true }).state;

  it("adds the number of the symbolic result, with its unit slot", () => {
    const arrow = key(symbolic(), "Tab");
    expect(sexpr(arrow.root)).toBe("(:= b x (→))");
    const s = key(arrow, "=");
    expect(sexpr(s.root)).toBe("(:= b x (→ =))");
    expect(toWire(s.root)).toMatchObject({ type: "Define", tail: { type: "Sym", keywords: [], number: { unit: null } } });
    // A second one adds nothing, and a plain evaluation has no number of its own.
    expect(key(s, "=").root).toEqual(s.root);
    expect(toWire(arrow.root)).not.toHaveProperty("tail.number");
  });

  it("is removed before the arrow", () => {
    const whole = { ...key(key(symbolic(), "Tab"), "="), focus: [], caret: null, explicit: false, side: "R" as const };
    const arrow = { ...key(whole, "Backspace"), focus: [], caret: null, explicit: false, side: "R" as const };
    expect(sexpr(arrow.root)).toBe("(:= b x (→))");
    expect(sexpr(key(arrow, "Backspace").root)).toBe("(:= b x)");
  });

  it("keeps the unit, also in an evaluation without a definition", () => {
    const stored = toEditing({ type: "Symbolic", expr: { type: "Ident", name: { segments: [{ text: "x", subscript: false }], label: null } }, keywords: [], number: { unit: null } });
    const open = withUnitSlot(stored);
    expect(get(open, [1]).type).toBe("Placeholder");
    expect(toWire(open)).toEqual(toWire(stored));
  });
});
