// Pure autocomplete for the structural editor. It never changes key resolution: the
// workbench asks for candidates after a key has been resolved, and Tab accepts the first
// candidate only when the caret is at the end of a non-empty identifier.

import { UNIT_NAMES } from "../math/units";
import { BUILTIN_ENTRIES, SUBSCRIPTED_BUILTINS } from "../catalog/builtins";
import { SYMBOLIC_KEYWORD_HELP, SYMBOLIC_KEYWORDS } from "../catalog/palettes";
import { get } from "./tree";
import { runCommand, typeText, type EditorState } from "./model";

export type CompletionKind = "defined" | "builtin" | "unit";

export type Completion = {
  name: string;
  kind: CompletionKind;
  /** Function signature; absent for worksheet names and units. */
  detail?: string;
  /** One-line description (built-in functions). */
  description?: string;
  /** The parts of a name written with a literal subscript (`F` and `max` of `F_max`). */
  segments?: NameSegment[];
};

export type NameSegment = { text: string; subscript: boolean };

/**
 * The parts of a worksheet name given in its linear form: `F_max` and `σ_{adm}` are a base and
 * a literal subscript; a name without `_` has none.
 */
export function nameSegments(name: string): NameSegment[] | undefined {
  const at = name.indexOf("_");
  if (at <= 0 || at === name.length - 1) return undefined;
  const tail = name.slice(at + 1);
  const subscript = tail.startsWith("{") && tail.endsWith("}") ? tail.slice(1, -1) : tail;
  return [{ text: name.slice(0, at), subscript: false }, { text: subscript, subscript: true }];
}

// Names, signatures and descriptions come from the function catalogue.
export const BUILTIN_COMPLETIONS: readonly Completion[] = BUILTIN_ENTRIES.map((entry) => ({
  name: entry.name,
  detail: entry.signature,
  description: entry.description,
  kind: "builtin" as const,
}));

/** The symbolic keywords, offered (and only they) in the keyword slot above `→`. */
export const SYMBOLIC_KEYWORD_COMPLETIONS: readonly Completion[] = SYMBOLIC_KEYWORDS.map((name) => ({
  name,
  kind: "builtin" as const,
  description: SYMBOLIC_KEYWORD_HELP[name] ? `Symbolic keyword: ${SYMBOLIC_KEYWORD_HELP[name]}` : "Symbolic keyword",
}));

/** Whether the caret is in the keyword of a symbolic evaluation (`simplify`, `solve`, ...). */
export function inKeywordSlot(editor: EditorState): boolean {
  const f = editor.focus;
  return f.length >= 2 && f[f.length - 1] === 0 && get(editor.root, f.slice(0, -1)).type === "KeywordGroup";
}

/** The keyword that opens a solve block: not a function, so not in the built-in catalogue. */
export const GIVEN_COMPLETION: Completion = {
  name: "Given",
  kind: "builtin",
  description: "Opens a solve block: constraints follow, then Find, Minerr, Minimize or Maximize",
};

export function completionCatalog(defined: ReadonlySet<string>): Completion[] {
  const result: Completion[] = [...defined].map((name) => {
    const segments = nameSegments(name);
    return segments ? { name, kind: "defined", segments } : { name, kind: "defined" };
  });
  result.push(...BUILTIN_COMPLETIONS, GIVEN_COMPLETION);
  for (const name of UNIT_NAMES) result.push({ name, kind: "unit" });
  return result;
}

/** The identifier prefix before the caret, or null when completion must stay inactive. */
export function completionPrefix(editor: EditorState): string | null {
  if (editor.explicit || !editor.caret) return null;
  const node = get(editor.root, editor.focus);
  if (node.type !== "Ident" || editor.caret.seg !== 0) return null;
  const text = node.name.segments[0]?.text ?? "";
  if (editor.caret.offset !== text.length || text.length === 0) return null;
  return text;
}

export function completions(editor: EditorState, catalog: readonly Completion[], limit = 8): Completion[] {
  const prefix = completionPrefix(editor);
  // One letter is not worth a list: it would swallow the arrow keys while the user types `s` or `i`
  // (found driving the real app: ArrowDown after a loop body chose a suggestion).
  if (!prefix || prefix.length < 2) return [];
  if (inKeywordSlot(editor)) catalog = SYMBOLIC_KEYWORD_COMPLETIONS;
  // The complete name stays in the list when a longer name starts with it (`vec`, `vec2str`), so its
  // signature shows; alone it is no list, so Enter and the arrows keep their meaning.
  if (!catalog.some((item) => item.name !== prefix && item.name.startsWith(prefix))) return [];
  const seen = new Set<string>();
  return catalog
    .filter((item) => item.name.startsWith(prefix))
    .sort((a, b) => {
      const aKind = a.kind === "defined" ? 0 : a.kind === "builtin" ? 1 : 2;
      const bKind = b.kind === "defined" ? 0 : b.kind === "builtin" ? 1 : 2;
      return aKind - bKind || a.name.localeCompare(b.name);
    })
    .filter((item) => !seen.has(item.name) && !!seen.add(item.name))
    .slice(0, limit);
}

/**
 * Completes the current identifier as one local undo step. A unit is inserted with its label
 * (`m@unit`), because a plain name in a value position is not a unit.
 */
export function acceptCompletion(editor: EditorState, completion: Completion): EditorState {
  const prefix = completionPrefix(editor);
  if (!prefix || !completion.name.startsWith(prefix)) return editor;
  const rest = completion.name.slice(prefix.length);
  const parts = completion.segments;
  if (parts && parts[0].text.startsWith(prefix)) {
    // A worksheet name with a literal subscript: the base, then the subscript as a subscript,
    // kept as one undo step.
    const fresh = { ...editor, past: [], future: [] };
    const base = typeText(fresh, parts[0].text.slice(prefix.length));
    const done = parts.slice(1).reduce((state, part) => typeText(runCommand(state, "literalSubscript"), part.text), base);
    return { ...done, past: [...editor.past, ...done.past.slice(0, 1)], future: [] };
  }
  const at = rest.indexOf("_");
  if (SUBSCRIPTED_BUILTINS.has(completion.name) && at >= 0) {
    // A subscripted built-in (`δ_ℝ`): the part after `_` is its literal subscript.
    const base = at > 0 ? typeText(editor, rest.slice(0, at)) : editor;
    return typeText(runCommand(base, "literalSubscript"), rest.slice(at + 1));
  }
  return typeText(editor, rest, completion.kind === "unit" ? "unit" : null);
}

/** The function (or name) under the editor focus, for F1 help; null on anything else. */
export function nameAtFocus(editor: EditorState): string | null {
  let node = get(editor.root, editor.focus);
  if (node.type === "Call") node = node.callee;
  if (node.type !== "Ident") return null;
  const segments: { text: string; subscript: boolean }[] = node.name.segments;
  if (segments.length === 2 && segments[1].subscript) {
    const joined = `${segments[0].text}_${segments[1].text}`;
    if (SUBSCRIPTED_BUILTINS.has(joined)) return joined;
  }
  return segments.length === 1 && segments[0].text ? segments[0].text : null;
}
