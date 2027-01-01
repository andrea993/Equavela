//! What the formulas of an older worksheet leave implicit and ours write out: the units and the
//! standard gravity, which are plain names there, and the loop of a definition whose index uses
//! range variables.

use super::redefine::{plot_expressions, reading_order};
use super::xmcd::Definitions;
use super::ImportReport;
use crate::ast::{Expr, Statement, StatementKind, Tail};
use crate::plot;
use crate::project::DocumentRegion;
use crate::richtext::{RichText, Run};
use crate::syntax::{parse_statement, print_expression, print_statement};
use crate::units;
use std::collections::HashSet;
use std::sync::Arc;

/// Writes out the implicit parts of every formula of `regions`.
pub(super) fn complete(regions: &mut [DocumentRegion], report: &mut ImportReport) {
    let defined = defined_anywhere(regions);
    let definitions = Definitions::without_units();
    for index in reading_order(regions) {
        match &mut regions[index] {
            DocumentRegion::Math(math) => {
                let mut statement = Statement::clone(&math.statement);
                if label(&mut statement, &defined) {
                    report.note(
                        "display-unit-dropped",
                        Some(&math.id),
                        "the result is shown in a multiple of a name that is not a unit (such as π or %); it is imported shown in SI",
                    );
                }
                let (statement, looped) = definitions.with_loops(statement, math.enabled);
                if looped {
                    report.note(
                        "range-definition-loop",
                        Some(&math.id),
                        "a definition indexed by range variables is imported as a program that loops over them",
                    );
                }
                // The places of the names in the text change with the labels.
                if let Ok(statement) = parse_statement(&print_statement(&statement)) {
                    math.statement = Arc::new(statement);
                }
            }
            DocumentRegion::Text(text) => {
                let mut rich = RichText::parse(&text.text);
                let mut changed = false;
                for run in rich.0.iter_mut().flat_map(|paragraph| &mut paragraph.runs) {
                    let Run::Math(run) = run else { continue };
                    let Ok(mut statement) = parse_statement(&run.text) else {
                        continue;
                    };
                    label(&mut statement, &defined);
                    let enabled = text.enabled && !run.disabled;
                    let (statement, _) = definitions.with_loops(statement, enabled);
                    let new = print_statement(&statement);
                    if new != run.text {
                        run.text = new;
                        run.statement = Some(Box::new(statement));
                        changed = true;
                    }
                }
                if changed {
                    text.text = rich.print();
                }
            }
            DocumentRegion::Plot(region) => {
                for text in plot_expressions(&mut region.plot) {
                    if let Ok(mut statement) = plot::expression_statement(text) {
                        label(&mut statement, &defined);
                        if let StatementKind::Evaluate { expr, .. } = &statement.kind {
                            *text = print_expression(expr);
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

/// The names the worksheet defines anywhere: a use above the definition is not a unit either.
fn defined_anywhere(regions: &[DocumentRegion]) -> HashSet<String> {
    let mut names = crate::fasthash::HashSet::default();
    for region in regions {
        match region {
            DocumentRegion::Math(math) if math.enabled => {
                units::definition_names(&math.statement, &mut names);
            }
            DocumentRegion::Text(text) if text.enabled => {
                let rich = RichText::parse(&text.text);
                for run in rich.0.iter().flat_map(|paragraph| &paragraph.runs) {
                    if let Run::Math(run) = run {
                        if let (false, Ok(statement)) = (run.disabled, parse_statement(&run.text)) {
                            units::definition_names(&statement, &mut names);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    names.into_iter().collect()
}

/// Labels the units and the standard gravity of `statement`. A symbolic evaluation keeps its plain
/// names: units are not used there. Gives whether the result lost a display unit that is not a unit.
fn label(statement: &mut Statement, defined: &HashSet<String>) -> bool {
    if matches!(
        statement.kind,
        StatementKind::Symbolic { .. }
            | StatementKind::Define {
                tail: Some(Tail::Sym { .. }),
                ..
            }
    ) {
        return false;
    }
    let defined = defined.iter().cloned().collect();
    units::label_units_and_gravity(statement, &defined);
    let (StatementKind::Evaluate { unit, .. }
    | StatementKind::Define {
        tail: Some(Tail::Eval { unit }),
        ..
    }) = &mut statement.kind
    else {
        return false;
    };
    let dropped = unit.as_ref().is_some_and(|unit| !is_unit_expression(unit));
    if dropped {
        *unit = None;
    }
    dropped
}

fn is_unit_expression(unit: &Expr) -> bool {
    crate::graph::expr_name_occurrences(unit)
        .iter()
        .all(|name| name.as_simple().is_some_and(units::is_unit))
}
