//! Functions redefined from their own earlier definition.
//!
//! In the imported formats `C(x) := max(0, C(x))` below another definition of `C` uses that
//! definition; in a worksheet of ours it is a recursion, which here never ends. The later
//! definition is therefore given a name of its own, `C2`, then `C3` and so on, and so are the
//! uses it reaches: the formulas below it, the plots and the math in the text.

use super::ImportReport;
use crate::ast::{Arg, Expr, ExprKind, Name, Segment, Statement, StatementKind, TargetKind};
use crate::graph::{self, Region};
use crate::plot::{self, AxisLimit, PlotSpec};
use crate::project::DocumentRegion;
use crate::richtext::{RichText, Run};
use crate::syntax::{parse_statement, print_name, print_statement};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

type Key = Vec<Segment>;

/// What parses a plot expression: the right side of a definition, as the plot itself reads it.
const PLOT_PREFIX: &str = "plot_axis := ";

/// Names of their own for the functions of `regions` redefined from their earlier definition.
pub(super) fn rename_redefined_functions(
    regions: &mut [DocumentRegion],
    report: &mut ImportReport,
) {
    let order = reading_order(regions);
    let unknowns = solve_unknowns(regions);
    let mut names = Names::of(regions);
    for index in order {
        match &mut regions[index] {
            DocumentRegion::Include(include) => names.included |= include.enabled,
            DocumentRegion::Math(math) => {
                let none = HashSet::new();
                let skip = unknowns.get(&math.id).unwrap_or(&none);
                let Some((statement, renamed)) =
                    names.statement(&print_statement(&math.statement), math.enabled, skip)
                else {
                    continue;
                };
                math.statement = Arc::new(statement);
                if let Some((old, new)) = renamed {
                    note(report, &math.id, &old, &new);
                }
            }
            DocumentRegion::Text(text) => {
                let mut rich = RichText::parse(&text.text);
                let mut changed = false;
                let runs = rich.0.iter_mut().flat_map(|paragraph| &mut paragraph.runs);
                let maths = runs.filter_map(|run| match run {
                    Run::Math(run) => Some(run),
                    Run::Text(_) => None,
                });
                for (position, run) in maths.enumerate() {
                    let enabled = text.enabled && !run.disabled;
                    let Some((statement, renamed)) =
                        names.statement(&run.text, enabled, &HashSet::new())
                    else {
                        continue;
                    };
                    changed = true;
                    run.text = print_statement(&statement);
                    run.statement = Some(Box::new(statement));
                    if let Some((old, new)) = renamed {
                        let id = crate::richtext::inline_region_id(&text.id, position);
                        note(report, &id, &old, &new);
                    }
                }
                if changed {
                    text.text = rich.print();
                }
            }
            DocumentRegion::Plot(region) => {
                for text in plot_expressions(&mut region.plot) {
                    names.plot_expression(text);
                }
            }
            DocumentRegion::Image(_) | DocumentRegion::Area(_) => {}
        }
    }
}

/// The indices of `regions` in reading order.
pub(super) fn reading_order(regions: &[DocumentRegion]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..regions.len()).collect();
    order.sort_by(|&a, &b| {
        let (a, b) = (&regions[a], &regions[b]);
        a.page()
            .cmp(&b.page())
            .then_with(|| a.y().total_cmp(&b.y()))
            .then_with(|| a.x().total_cmp(&b.x()))
            .then_with(|| a.id().cmp(b.id()))
    });
    order
}

fn note(report: &mut ImportReport, id: &str, old: &str, new: &str) {
    let source = report
        .source_regions
        .iter()
        .find(|(imported, _)| imported == id)
        .map(|(_, source)| source.clone())
        .unwrap_or_else(|| id.to_owned());
    report.note(
        "function-renamed",
        Some(&source),
        format!(
            "`{old}` is redefined from its own earlier definition: this definition, and the formulas below that use it, take the name `{new}`"
        ),
    );
}

/// The names of the worksheet at one point of its reading order.
struct Names {
    /// The names a definition above, or a global definition anywhere, gives a value to.
    defined: HashSet<Key>,
    /// The name that stands for a redefined function here.
    current: HashMap<Key, Name>,
    /// The last number given to a function.
    numbers: HashMap<Key, u32>,
    /// Every name written in the worksheet, which a new name must not repeat.
    taken: HashSet<String>,
    /// Whether an included worksheet above may define a name.
    included: bool,
}

impl Names {
    fn of(regions: &mut [DocumentRegion]) -> Names {
        let mut names = Names {
            defined: HashSet::new(),
            current: HashMap::new(),
            numbers: HashMap::new(),
            taken: HashSet::new(),
            included: false,
        };
        for region in regions {
            match region {
                DocumentRegion::Math(math) => {
                    names.take(&math.statement);
                    if math.enabled
                        && matches!(math.statement.kind, StatementKind::GlobalDefine { .. })
                    {
                        names
                            .defined
                            .extend(graph::worksheet_names_defined(&math.statement));
                    }
                }
                DocumentRegion::Text(text) => {
                    for run in RichText::parse(&text.text).0.iter().flat_map(|p| &p.runs) {
                        if let Run::Math(run) = run {
                            if let Ok(statement) = parse_statement(&run.text) {
                                names.take(&statement);
                            }
                        }
                    }
                }
                DocumentRegion::Plot(region) => {
                    for text in plot_expressions(&mut region.plot) {
                        if let Ok(statement) = plot::expression_statement(text) {
                            names.take(&statement);
                        }
                    }
                }
                _ => {}
            }
        }
        names
    }

    fn take(&mut self, statement: &Statement) {
        fn walk(value: &serde_json::Value, out: &mut HashSet<String>) {
            match value {
                serde_json::Value::Object(map) => {
                    if map.get("segments").is_some_and(|s| s.is_array()) {
                        if let Ok(mut name) = serde_json::from_value::<Name>(value.clone()) {
                            name.label = None;
                            out.insert(print_name(&name));
                            return;
                        }
                    }
                    map.values().for_each(|child| walk(child, out));
                }
                serde_json::Value::Array(items) => items.iter().for_each(|item| walk(item, out)),
                _ => {}
            }
        }
        if let Ok(value) = serde_json::to_value(statement) {
            walk(&value, &mut self.taken);
        }
    }

    /// A free name for the next definition of `name`: `C2`, `C3`, … A name that ends with a digit
    /// takes the number apart (`F1` gives `F1_2`), because `F12` would read as another name.
    fn next_name(&mut self, name: &Name) -> Name {
        let mut number = self.numbers.get(&name.segments).copied().unwrap_or(1);
        loop {
            number += 1;
            let mut new = Name {
                label: None,
                ..name.clone()
            };
            let last = new.segments.last_mut().expect("a name has a segment");
            if !last.text.ends_with(|c: char| c.is_ascii_digit()) {
                last.text.push_str(&number.to_string());
            } else if last.subscript {
                last.text.push_str(&format!(".{number}"));
            } else {
                new.segments.push(Segment {
                    text: number.to_string(),
                    subscript: true,
                });
            }
            let text = print_name(&new);
            let known = crate::units::is_unit(&text)
                || crate::constants::constant_name(&new).is_some()
                || crate::codegen::BUILTINS.iter().any(|(b, _)| *b == text);
            if !known && self.taken.insert(text) {
                self.numbers.insert(name.segments.clone(), number);
                return new;
            }
        }
    }

    /// Rewrites the statement `text`, and then counts what it defines. Gives the new statement
    /// when it changed, with the old and the new name when it is a redefinition.
    #[allow(clippy::type_complexity)]
    fn statement(
        &mut self,
        text: &str,
        enabled: bool,
        skip: &HashSet<Key>,
    ) -> Option<(Statement, Option<(String, String)>)> {
        let statement = parse_statement(text).ok()?;
        // Global definitions are calculated before the others: they see none of the new names.
        if enabled && matches!(statement.kind, StatementKind::GlobalDefine { .. }) {
            return None;
        }
        let head = enabled
            .then(|| self.redefinition(&statement))
            .flatten()
            .map(|(name, span)| (self.next_name(&name), name, span));
        let mut edits = match &head {
            Some((new, old, span)) => {
                // With another name at the head, its own name reads the earlier definition.
                let other = with_head(&statement, new);
                let mut edits = self.edits(text, &other, skip);
                edits.push((span.range(), labelled(new, old)));
                edits
            }
            None => self.edits(text, &statement, skip),
        };
        let renamed = head.map(|(new, old, _)| {
            let names = (print_name(&old), print_name(&new));
            self.current.insert(old.segments.clone(), new);
            self.defined.insert(old.segments);
            names
        });
        if enabled && renamed.is_none() {
            for key in graph::worksheet_names_defined(&statement) {
                self.current.remove(&key);
                self.defined.insert(key);
            }
        }
        if edits.is_empty() {
            return None;
        }
        Some((parse_statement(&splice(text, &mut edits)).ok()?, renamed))
    }

    /// The function a statement redefines from its earlier definition, and where its name is.
    fn redefinition(&self, statement: &Statement) -> Option<(Name, crate::ast::Span)> {
        let StatementKind::Define { target, rhs, .. } = &statement.kind else {
            return None;
        };
        let TargetKind::FunctionHead { name, params } = &target.kind else {
            return None;
        };
        let own = &name.name.segments;
        if own.iter().all(|segment| segment.text.is_empty()) {
            return None;
        }
        let other = with_head(statement, &Name::plain("w_head"));
        let reads = graph::worksheet_names_read(&other)
            .iter()
            .filter(|(read, _)| read.segments == *own)
            .count();
        if reads == 0 {
            return None;
        }
        // Without a definition here, an included worksheet may hold it; only a call with exactly
        // the parameters, which as a recursion cannot end, tells that it does.
        let params: Vec<&Name> = params.iter().map(|param| &param.name).collect();
        let earlier = self.defined.contains(own)
            || (self.included && reads == calls_with_parameters(rhs, own, &params));
        earlier.then(|| (name.name.clone(), name.span))
    }

    /// The new text of each name of `statement`, parsed from `text`, that reads a renamed function.
    fn edits(
        &self,
        text: &str,
        statement: &Statement,
        skip: &HashSet<Key>,
    ) -> Vec<(std::ops::Range<usize>, String)> {
        graph::worksheet_names_read(statement)
            .into_iter()
            .filter(|(name, _)| !skip.contains(&name.segments))
            .filter_map(|(name, span)| {
                let new = self.current.get(&name.segments)?;
                // The place must hold the name alone.
                let written = text.get(span.range())?;
                (written == print_name(&name)).then(|| (span.range(), labelled(new, &name)))
            })
            .collect()
    }

    fn plot_expression(&self, text: &mut String) {
        let source = format!("{PLOT_PREFIX}{text}");
        let Ok(statement) = parse_statement(&source) else {
            return;
        };
        let mut edits = self.edits(&source, &statement, &HashSet::new());
        if !edits.is_empty() {
            *text = splice(&source, &mut edits)[PLOT_PREFIX.len()..].to_owned();
        }
    }
}

/// `new` with the label `old` is written with.
fn labelled(new: &Name, old: &Name) -> String {
    print_name(&Name {
        label: old.label,
        ..new.clone()
    })
}

fn splice(text: &str, edits: &mut Vec<(std::ops::Range<usize>, String)>) -> String {
    edits.sort_by_key(|(range, _)| range.start);
    edits.dedup_by_key(|(range, _)| range.start);
    let mut out = text.to_owned();
    for (range, new) in edits.iter().rev() {
        out.replace_range(range.clone(), new);
    }
    out
}

/// The function definition `statement` with the name `name` at its head.
fn with_head(statement: &Statement, name: &Name) -> Statement {
    let mut statement = statement.clone();
    if let StatementKind::Define { target, .. } = &mut statement.kind {
        if let TargetKind::FunctionHead { name: head, .. } = &mut target.kind {
            head.name = name.clone();
        }
    }
    statement
}

/// How many calls of `function` in `expr` pass exactly `params`.
fn calls_with_parameters(expr: &Expr, function: &[Segment], params: &[&Name]) -> usize {
    fn is_ident(value: &Expr, wanted: &[Segment]) -> bool {
        matches!(&value.kind, ExprKind::Ident { name } if name.segments == wanted)
    }
    fn walk(value: &serde_json::Value, check: &dyn Fn(&Expr) -> bool) -> usize {
        match value {
            serde_json::Value::Object(map) => {
                let own = map.get("type").and_then(|t| t.as_str()) == Some("Call")
                    && serde_json::from_value::<Expr>(value.clone()).is_ok_and(|e| check(&e));
                usize::from(own) + map.values().map(|child| walk(child, check)).sum::<usize>()
            }
            serde_json::Value::Array(items) => items.iter().map(|item| walk(item, check)).sum(),
            _ => 0,
        }
    }
    let check = |expr: &Expr| match &expr.kind {
        ExprKind::Call { callee, args } => is_ident(callee, function)
            && args.len() == params.len()
            && args.iter().zip(params).all(
                |(arg, param)| matches!(arg, Arg::Expr { expr } if is_ident(expr, &param.segments)),
            ),
        _ => false,
    };
    serde_json::to_value(expr).map_or(0, |value| walk(&value, &check))
}

/// For each region of a solve block, the unknown functions of its `odesolve`: inside the block
/// their names are not the functions of the worksheet.
fn solve_unknowns(regions: &[DocumentRegion]) -> HashMap<String, HashSet<Key>> {
    let mut maths: Vec<&Region> = regions
        .iter()
        .filter_map(|region| match region {
            DocumentRegion::Math(math) if math.enabled => Some(&**math),
            _ => None,
        })
        .collect();
    maths.sort_by(|a, b| graph::compare_regions(a, b));
    let mut out = HashMap::new();
    let mut open: Option<Vec<&str>> = None;
    for math in maths {
        if graph::is_given_statement(&math.statement) {
            open.get_or_insert_default();
            continue;
        }
        let Some(block) = open.as_mut() else { continue };
        block.push(&math.id);
        if graph::calls_solving_function(&math.statement) {
            let unknowns: HashSet<Key> = graph::odesolve_names(&math.statement)
                .into_iter()
                .map(|name| name.segments)
                .collect();
            for id in open.take().unwrap_or_default() {
                if !unknowns.is_empty() {
                    out.insert(id.to_owned(), unknowns.clone());
                }
            }
        }
    }
    out
}

/// The expressions of a plot: limits, reference lines and traces.
pub(super) fn plot_expressions(plot: &mut PlotSpec) -> Vec<&mut String> {
    fn limit(limit: &mut AxisLimit) -> Option<&mut String> {
        match limit {
            AxisLimit::Expression(text) => Some(text),
            AxisLimit::Value(_) => None,
        }
    }
    let mut out = Vec::new();
    for axis in [&mut plot.axes.x, &mut plot.axes.y, &mut plot.axes.y2] {
        out.extend(axis.min.as_mut().and_then(limit));
        out.extend(axis.max.as_mut().and_then(limit));
    }
    for line in &mut plot.reference_lines {
        out.extend(limit(&mut line.value));
    }
    for trace in &mut plot.traces {
        out.extend([&mut trace.x, &mut trace.y, &mut trace.z]);
    }
    out.retain(|text| !text.trim().is_empty());
    out
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::project::DocumentId;

    /// The worksheet of `regions` (the text after `- ` of each) once its functions are renamed.
    fn renamed(regions: &[&str]) -> String {
        converted(regions, |regions| {
            rename_redefined_functions(regions, &mut ImportReport::default())
        })
    }

    /// The worksheet of `regions` after the import step `step`.
    pub(in crate::mcdx) fn converted(
        regions: &[&str],
        step: impl FnOnce(&mut Vec<DocumentRegion>),
    ) -> String {
        let mut text = String::from("format: equavela-worksheet/3\nregions:\n");
        for (index, region) in regions.iter().enumerate() {
            text.push_str(&format!(
                "  - id: r{index}\n    page: 1\n    at: [54, {}]\n    {region}\n",
                72 + 20 * index
            ));
        }
        let id = DocumentId::new("/t.eqv").unwrap();
        let mut document = crate::worksheet_file::parse_document(id, &text)
            .unwrap()
            .document;
        let mut regions: Vec<DocumentRegion> = document
            .regions
            .iter()
            .map(|region| DocumentRegion::clone(region))
            .collect();
        step(&mut regions);
        document.regions = regions.into_iter().map(Arc::new).collect();
        crate::worksheet_writer::write_document(&document).unwrap()
    }

    fn check(regions: &[&str], expected: &[&str]) {
        let text = renamed(regions);
        for expected in expected {
            assert!(text.contains(expected), "{expected}: {text}");
        }
    }

    #[test]
    fn a_plot_draws_the_definition_above_it() {
        let plot = "plot: {type: xy, axes: {x: {min: \"C(0)\"}}, traces: [{id: trace-1, x: \"x\", y: \"2·C(x)\"}]}";
        check(
            &["math: \"C(x) := x\"", "math: \"C(x) := C(x) + 1\"", plot],
            &["y: \"2·C2(x)\"", "min: \"C2(0)\""],
        );
    }

    #[test]
    fn a_name_with_a_subscript_and_other_arguments_are_renamed() {
        check(
            &[
                "math: \"C_t(d) := d\"",
                "math: \"C_t(n) := C_t(2·n)\"",
                "math: \"a := C_t(1)\"",
            ],
            &["C_t2(n) := C_t(2·n)", "a := C_t2(1)"],
        );
    }

    #[test]
    fn a_local_of_a_program_is_not_the_function() {
        check(
            &[
                "math: \"C(x) := x\"",
                "math: \"C(x) := C(x) + 1\"",
                "math: \"g(x) := program { C ← x; C + 1 }\"",
                "math: \"h(x) := program { C ← C(x); C + 1 }\"",
            ],
            &["C ← x", "C ← C2(x)"],
        );
    }

    #[test]
    fn a_disabled_definition_gives_no_name() {
        check(
            &[
                "math: \"C(x) := x\"\n    enabled: false",
                "math: \"C(x) := C(x - 1)\"",
                "math: \"C(1) =\"",
            ],
            &["C(x) := C(x - 1)", "C(1) ="],
        );
    }

    #[test]
    fn below_an_include_only_a_call_with_the_parameters_is_the_earlier_definition() {
        check(
            &[
                "math: \"A(S) := \\\\vec(A(S))\"",
                "include: lib.eqv",
                "math: \"N(S) := \\\\vec(N(S))\"",
                "math: \"F(n) := if(n ≤ 1, 1, n·F(n - 1))\"",
                "math: \"N(1) =\"",
            ],
            &[
                "A(S) := \\vec(A(S))",
                "N2(S) := \\vec(N(S))",
                "F(n) := ",
                "N2(1) =",
            ],
        );
    }

    #[test]
    fn the_unknown_of_a_differential_equation_is_not_the_function() {
        check(
            &[
                "math: \"y(t) := t\"",
                "math: \"y(t) := y(t) + 1\"",
                "math: \"Given\"",
                "math: \"y'(t) == -y(t)\"",
                "math: \"y(0) == 1\"",
                "math: \"u := odesolve(y(t), 5)\"",
                "math: \"y(3) =\"",
            ],
            &["y2(t) := y(t) + 1", "y(0) ", "odesolve(y(t), 5)", "y2(3) ="],
        );
    }
}
