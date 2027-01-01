//! Names that the worksheet takes the value of away.
//!
//! In the older formats `K := K` frees `K` in the symbolic evaluations below it and keeps its
//! number; in a worksheet of ours it forgets `K` altogether. Where no number of `K` is used
//! below, the two are the same and the region stays. Elsewhere the region is left out, and the
//! symbolic evaluations that use `K` say so themselves: `K·x →` becomes `K·x →[syms, K]`.
//! In the newer format `clear(K)` forgets the name and becomes our `K := K`; `clear` with the
//! subscript `sym` frees it, as the older `K := K`.

use super::redefine::{plot_expressions, reading_order};
use super::ImportReport;
use crate::ast::{
    Arg, Expr, ExprKind, Ident, KeywordGroup, Name, Segment, Span, Statement, StatementKind, Tail,
    Target, TargetKind,
};
use crate::graph;
use crate::plot;
use crate::project::DocumentRegion;
use crate::richtext::{RichText, Run};
use crate::syntax::{parse_statement, print_name, print_statement};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

type Key = Vec<Segment>;

/// What a statement does with the names it reads.
enum Role {
    /// An included worksheet, which may define any name.
    Include,
    /// A global definition, calculated before all the others.
    Global,
    /// It takes the value of these names away, and their number too when `number` is set.
    Forget { names: Vec<Name>, number: bool },
    /// It evaluates with symbols; what it defines holds them.
    Symbolic,
    /// It defines a function, which reads its names when it is called.
    Function,
    /// It needs the numbers.
    Number,
    /// It is only shown.
    Shown,
}

/// A statement of the worksheet, in reading order.
struct Item {
    /// The region, and the place of the math run in a text region.
    region: usize,
    run: Option<usize>,
    statement: Option<Statement>,
    role: Role,
    /// The names read, in the order they are written.
    reads: Vec<Name>,
    defines: Vec<Key>,
}

/// What an item becomes.
enum Change {
    Statement(Box<Statement>),
    /// The names still forgotten, one region each, and the ones that `syms` frees instead.
    Names {
        forgotten: Vec<Name>,
        freed: Vec<Name>,
    },
}

/// Rewrites what `regions` forget. `clear` says whether the format has that function.
pub(super) fn free_symbolic_names(
    regions: &mut Vec<DocumentRegion>,
    clear: bool,
    report: &mut ImportReport,
) {
    let items = items(regions, clear);
    let mut changes: HashMap<(usize, Option<usize>), Change> = changes(&items)
        .into_iter()
        .map(|(index, change)| ((items[index].region, items[index].run), change))
        .collect();
    if changes.is_empty() {
        return;
    }
    let mut removed: HashSet<String> = HashSet::new();
    // The regions to add, with the index of the one they follow.
    let mut added: Vec<(usize, DocumentRegion)> = Vec::new();
    for (index, region) in regions.iter_mut().enumerate() {
        match region {
            DocumentRegion::Math(math) => match changes.remove(&(index, None)) {
                Some(Change::Statement(statement)) => math.statement = Arc::new(*statement),
                Some(Change::Names { forgotten, freed }) => {
                    note(report, &math.id, &freed);
                    if forgotten.is_empty() {
                        removed.insert(math.id.clone());
                    }
                    for (position, name) in forgotten.iter().enumerate() {
                        let statement = Arc::new(own_name(name));
                        if position == 0 {
                            math.statement = statement;
                            continue;
                        }
                        let mut region = (**math).clone();
                        region.id = format!("{}-{}", math.id, position + 1);
                        region.x += 72.0 * position as f64;
                        region.statement = statement;
                        added.push((index, DocumentRegion::Math(Box::new(region))));
                    }
                }
                None => {}
            },
            DocumentRegion::Text(text) => {
                if !changes.keys().any(|(region, _)| *region == index) {
                    continue;
                }
                let mut rich = RichText::parse(&text.text);
                let runs = rich.0.iter_mut().flat_map(|paragraph| &mut paragraph.runs);
                let maths = runs.filter_map(|run| match run {
                    Run::Math(run) => Some(run),
                    Run::Text(_) => None,
                });
                for (position, run) in maths.enumerate() {
                    let statement = match changes.remove(&(index, Some(position))) {
                        Some(Change::Statement(statement)) => statement,
                        Some(Change::Names { forgotten, freed }) => {
                            note(report, &text.id, &freed);
                            match forgotten.first() {
                                Some(name) => Box::new(own_name(name)),
                                // The sentence keeps its math, which is no longer calculated.
                                None => {
                                    run.disabled = true;
                                    continue;
                                }
                            }
                        }
                        None => continue,
                    };
                    run.text = print_statement(&statement);
                    run.statement = Some(statement);
                }
                text.text = rich.print();
            }
            _ => {}
        }
    }
    for (index, region) in added.into_iter().rev() {
        regions.insert(index + 1, region);
    }
    regions.retain(|region| !removed.contains(region.id()));
    for id in &removed {
        report.region_formats.remove(id);
    }
}

/// The statements of `regions` in reading order.
fn items(regions: &mut [DocumentRegion], clear: bool) -> Vec<Item> {
    let mut items = Vec::new();
    // The names read by the conditions of an open solve block: its closing call uses them.
    let mut block: Option<Vec<Name>> = None;
    for index in reading_order(regions) {
        let mut push = |run: Option<usize>, statement: Statement| {
            let mut item = item(index, run, statement, clear);
            let statement = item.statement.as_ref().expect("an item of a statement");
            if graph::is_given_statement(statement) {
                block = Some(Vec::new());
            } else if let Some(names) = &mut block {
                names.append(&mut item.reads);
                if graph::calls_solving_function(statement) {
                    item.reads = block.take().unwrap_or_default();
                }
            }
            items.push(item);
        };
        match &mut regions[index] {
            DocumentRegion::Include(include) if include.enabled => items.push(Item {
                region: index,
                run: None,
                statement: None,
                role: Role::Include,
                reads: Vec::new(),
                defines: Vec::new(),
            }),
            DocumentRegion::Math(math) if math.enabled => {
                push(None, Statement::clone(&math.statement));
            }
            DocumentRegion::Text(text) if text.enabled => {
                let rich = RichText::parse(&text.text);
                let runs = rich.0.iter().flat_map(|paragraph| &paragraph.runs);
                let maths = runs.filter_map(|run| match run {
                    Run::Math(run) => Some(run),
                    Run::Text(_) => None,
                });
                for (position, run) in maths.enumerate() {
                    if let (false, Ok(statement)) = (run.disabled, parse_statement(&run.text)) {
                        push(Some(position), statement);
                    }
                }
            }
            DocumentRegion::Plot(region) if region.enabled => {
                let statements = plot_expressions(&mut region.plot)
                    .into_iter()
                    .filter_map(|text| plot::expression_statement(text).ok());
                items.push(Item {
                    region: index,
                    run: None,
                    reads: statements.flat_map(|s| names_read(&s)).collect(),
                    statement: None,
                    role: Role::Number,
                    defines: Vec::new(),
                });
            }
            _ => {}
        }
    }
    items
}

fn item(region: usize, run: Option<usize>, statement: Statement, clear: bool) -> Item {
    let role = if let Some(name) = graph::forgotten_name(&statement) {
        Role::Forget {
            names: vec![name.clone()],
            number: false,
        }
    } else if let Some((names, number)) = clear.then(|| cleared(&statement)).flatten() {
        Role::Forget { names, number }
    } else {
        match &statement.kind {
            StatementKind::GlobalDefine { .. } => Role::Global,
            StatementKind::Symbolic { .. }
            | StatementKind::Define {
                tail: Some(Tail::Sym { .. }),
                ..
            } => Role::Symbolic,
            StatementKind::Define { target, .. }
                if matches!(target.kind, TargetKind::FunctionHead { .. }) =>
            {
                Role::Function
            }
            StatementKind::ExprRegion { .. } => Role::Shown,
            _ => Role::Number,
        }
    };
    Item {
        region,
        run,
        reads: names_read(&statement),
        defines: graph::worksheet_names_defined(&statement),
        statement: Some(statement),
        role,
    }
}

fn names_read(statement: &Statement) -> Vec<Name> {
    let mut read = graph::worksheet_names_read(statement);
    read.sort_by_key(|(_, span)| span.start);
    read.into_iter()
        .map(|(name, _)| Name {
            label: None,
            ..name
        })
        .collect()
}

/// The names of a `clear`, and whether their number is forgotten too.
fn cleared(statement: &Statement) -> Option<(Vec<Name>, bool)> {
    let StatementKind::ExprRegion { expr } = &statement.kind else {
        return None;
    };
    let ExprKind::Call { callee, args } = &expr.kind else {
        return None;
    };
    let ExprKind::Ident { name } = &callee.kind else {
        return None;
    };
    let number = match print_name(&Name {
        label: None,
        ..name.clone()
    })
    .as_str()
    {
        "clear" => true,
        "clear_sym" | "clear.sym" => false,
        _ => return None,
    };
    let names: Vec<Name> = args
        .iter()
        .map(|arg| match arg {
            Arg::Expr { expr } => match &expr.kind {
                ExprKind::Ident { name } => Some(Name {
                    label: None,
                    ..name.clone()
                }),
                _ => None,
            },
            _ => None,
        })
        .collect::<Option<_>>()?;
    (!names.is_empty()).then_some((names, number))
}

/// What changes, by the index of the item.
fn changes(items: &[Item]) -> Vec<(usize, Change)> {
    // The names with a definition above, or a global definition anywhere.
    let mut defined: HashSet<Key> = items
        .iter()
        .filter(|item| matches!(item.role, Role::Global))
        .flat_map(|item| item.defines.iter().cloned())
        .collect();
    let mut included = false;
    // The names that `syms` must free here, and the ones each definition brings with it.
    let mut free: HashSet<Key> = HashSet::new();
    let mut carried: HashMap<Key, Vec<Name>> = HashMap::new();
    let mut out = Vec::new();
    for (index, item) in items.iter().enumerate() {
        match &item.role {
            Role::Include => included = true,
            Role::Global => {}
            Role::Forget { names, number } => {
                let (freed, forgotten): (Vec<Name>, Vec<Name>) =
                    names.iter().cloned().partition(|name| {
                        !number
                            && (included || defined.contains(&name.segments))
                            && uses_number(&items[index..], &name.segments)
                    });
                for name in names {
                    carried.remove(&name.segments);
                    free.remove(&name.segments);
                }
                for name in &forgotten {
                    defined.remove(&name.segments);
                }
                free.extend(freed.iter().map(|name| name.segments.clone()));
                if let Some(Statement {
                    kind:
                        StatementKind::Define {
                            rhs,
                            tail: Some(Tail::Eval { unit }),
                            ..
                        },
                    span,
                }) = &item.statement
                {
                    // `K := K =` shows the number.
                    if !freed.is_empty() {
                        let kind = StatementKind::Evaluate {
                            expr: rhs.clone(),
                            unit: unit.clone(),
                        };
                        out.push((
                            index,
                            Change::Statement(Box::new(Statement { kind, span: *span })),
                        ));
                    }
                } else if !freed.is_empty() || !is_own_name(item) {
                    out.push((index, Change::Names { forgotten, freed }));
                }
            }
            role => {
                let symbolic = matches!(role, Role::Symbolic);
                let names = free_names(item, &free, &carried);
                for key in &item.defines {
                    free.remove(key);
                    // A symbolic result holds its free names already.
                    if symbolic || names.is_empty() {
                        carried.remove(key);
                    } else {
                        carried.insert(key.clone(), names.clone());
                    }
                    defined.insert(key.clone());
                }
                if let (true, Some(statement)) = (symbolic, &item.statement) {
                    if let Some(statement) = with_syms(statement, &names) {
                        out.push((index, Change::Statement(Box::new(statement))));
                    }
                }
            }
        }
    }
    out
}

fn is_own_name(item: &Item) -> bool {
    item.statement
        .as_ref()
        .is_some_and(|statement| graph::forgotten_name(statement).is_some())
}

/// Whether a number of `key` is used after the first of `items`, which takes its value away:
/// until it is defined again, by itself or through a definition made in between.
fn uses_number(items: &[Item], key: &Key) -> bool {
    let shown = items[0].statement.as_ref().is_some_and(|statement| {
        matches!(
            statement.kind,
            StatementKind::Define {
                tail: Some(Tail::Eval { .. }),
                ..
            }
        )
    });
    if shown {
        return true;
    }
    let mut visible = true;
    let mut holders: HashSet<&Key> = HashSet::new();
    for item in &items[1..] {
        let read = item
            .reads
            .iter()
            .any(|name| (visible && name.segments == *key) || holders.contains(&name.segments));
        match &item.role {
            Role::Include | Role::Global | Role::Shown => continue,
            Role::Forget { names, number } => {
                let named = names.iter().any(|name| name.segments == *key);
                let shows = matches!(
                    item.statement.as_ref().map(|statement| &statement.kind),
                    Some(StatementKind::Define { tail: Some(_), .. })
                );
                if visible && named && shows {
                    return true;
                }
                visible &= !(named && *number);
                continue;
            }
            Role::Number if read => return true,
            _ => {}
        }
        for defined in &item.defines {
            if read {
                holders.insert(defined);
            } else {
                holders.remove(defined);
            }
            visible &= defined != key;
        }
        if !visible && holders.is_empty() {
            return false;
        }
    }
    false
}

/// The free names that `item` reads, itself or through the definitions it uses.
fn free_names(item: &Item, free: &HashSet<Key>, carried: &HashMap<Key, Vec<Name>>) -> Vec<Name> {
    let mut out: Vec<Name> = Vec::new();
    let mut add = |name: &Name| {
        if !out.iter().any(|known| known.segments == name.segments) {
            out.push(name.clone());
        }
    };
    for name in &item.reads {
        if free.contains(&name.segments) {
            add(name);
        } else if let Some(names) = carried.get(&name.segments) {
            names.iter().for_each(&mut add);
        }
    }
    out
}

/// The symbolic evaluation `statement` with `names` kept as symbols, when it needs to say so:
/// the variable of a keyword (`coeffs, z`) is free by itself.
fn with_syms(statement: &Statement, names: &[Name]) -> Option<Statement> {
    let mut statement = statement.clone();
    let (StatementKind::Symbolic { keywords, .. }
    | StatementKind::Define {
        tail: Some(Tail::Sym { keywords, .. }),
        ..
    }) = &mut statement.kind
    else {
        return None;
    };
    let own: HashSet<&Key> = keywords
        .iter()
        .filter(|group| super::math::VARIABLE_KEYWORDS.contains(&&*print_name(&group.keyword.name)))
        .flat_map(|group| &group.args)
        .filter_map(|arg| match &arg.kind {
            ExprKind::Ident { name } => Some(&name.segments),
            _ => None,
        })
        .collect();
    let args: Vec<Expr> = names
        .iter()
        .filter(|name| !own.contains(&name.segments))
        .map(ident)
        .collect();
    if args.is_empty() {
        return None;
    }
    keywords.insert(
        0,
        KeywordGroup {
            keyword: Ident::new(Name::plain("syms")),
            args,
            span: Span::default(),
        },
    );
    Some(statement)
}

fn note(report: &mut ImportReport, id: &str, names: &[Name]) {
    if names.is_empty() {
        return;
    }
    let source = report
        .source_regions
        .iter()
        .find(|(imported, _)| imported == id)
        .map(|(_, source)| source.clone())
        .unwrap_or_else(|| id.to_owned());
    let list: Vec<String> = names.iter().map(print_name).collect();
    let list = list.join(", ");
    report.note(
        "symbolic-names",
        Some(&source),
        format!(
            "`{list}` is a symbol in the symbolic evaluations below and a number elsewhere: this region is left out, and those evaluations have the keyword `syms`"
        ),
    );
}

/// The statement `name := name`, which forgets the name.
fn own_name(name: &Name) -> Statement {
    Statement {
        kind: StatementKind::Define {
            target: Target::new(TargetKind::Ident { name: name.clone() }, Span::default()),
            rhs: ident(name),
            tail: None,
        },
        span: Span::default(),
    }
}

fn ident(name: &Name) -> Expr {
    Expr::synth(ExprKind::Ident { name: name.clone() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcdx::redefine::tests::converted;

    /// The math of the worksheet `math` after the step, one text per region.
    fn freed(clear: bool, math: &[&str]) -> Vec<String> {
        let regions: Vec<String> = math.iter().map(|m| format!("math: \"{m}\"")).collect();
        let regions: Vec<&str> = regions.iter().map(String::as_str).collect();
        converted(&regions, |regions| {
            free_symbolic_names(regions, clear, &mut ImportReport::default())
        })
        .lines()
        .filter_map(|line| line.trim().strip_prefix("math: \"")?.strip_suffix('"'))
        .map(str::to_owned)
        .collect()
    }

    fn check(clear: bool, math: &[&str], expected: &[&str]) {
        assert_eq!(freed(clear, math), expected, "{math:?}");
    }

    #[test]
    fn a_name_used_only_as_a_symbol_is_forgotten() {
        let math = ["K := 3", "K := K", "K·x →", "c := K·x →[expand]", "c →"];
        check(false, &math, &math);
        // A definition in between starts again: the number below is not the forgotten one.
        let math = ["K := 3", "K := K", "K·x →", "K := 5", "K ="];
        check(false, &math, &math);
        // Nothing to keep: the name has no value above.
        let math = ["z := z", "z·x →", "z ="];
        check(false, &math, &math);
    }

    #[test]
    fn a_name_used_as_a_number_too_is_freed_where_it_is_a_symbol() {
        check(
            false,
            &["K := 3", "K·x →", "K := K", "K·x →[expand]", "K ="],
            &["K := 3", "K·x →", "K·x →[syms, K][expand]", "K ="],
        );
        // The number is used through a symbolic result, a function and a function of it.
        check(
            false,
            &[
                "K := 3",
                "T := 2",
                "K := K",
                "T := T",
                "c := (K·z + T)^2 →[coeffs, z]",
                "G(z) := c[0]·z + K",
                "G(z) →",
                "G(1) =",
            ],
            &[
                "K := 3",
                "T := 2",
                "c := (K·z + T)^2 →[syms, K, T][coeffs, z]",
                "G(z) := c[0]·z + K",
                "G(z) →[syms, K]",
                "G(1) =",
            ],
        );
        // `K := K =` shows the number.
        check(
            false,
            &["K := 3", "K := K =", "K·x →"],
            &["K := 3", "K =", "K·x →[syms, K]"],
        );
    }

    #[test]
    fn a_new_definition_ends_what_was_freed() {
        check(
            false,
            &[
                "K := 3",
                "K := K",
                "G(x) := K·x",
                "K =",
                "K := 5",
                "K·x →",
                "G(x) →",
            ],
            &[
                "K := 3",
                "G(x) := K·x",
                "K =",
                "K := 5",
                "K·x →",
                "G(x) →[syms, K]",
            ],
        );
    }

    #[test]
    fn the_variable_of_a_keyword_needs_no_syms() {
        check(
            false,
            &[
                "z := 3",
                "z := z",
                "(z + 1)^2 →[coeffs, z]",
                "z + 1 →",
                "z =",
            ],
            &[
                "z := 3",
                "(z + 1)^2 →[coeffs, z]",
                "z + 1 →[syms, z]",
                "z =",
            ],
        );
    }

    #[test]
    fn a_symbolic_solve_block_reads_the_names_of_its_conditions() {
        check(
            false,
            &[
                "K := 3",
                "K := K",
                "Given",
                "K·x == 1",
                "r := find(x) →",
                "K =",
            ],
            &[
                "K := 3",
                "Given",
                "K·x == 1",
                "r := find(x) →[syms, K]",
                "K =",
            ],
        );
    }

    #[test]
    fn clear_forgets_and_clear_sym_frees() {
        check(
            true,
            &["K := 3", "T := 2", "clear(K, T)", "K·x →", "K ="],
            &["K := 3", "T := 2", "K := K", "T := T", "K·x →", "K ="],
        );
        check(
            true,
            &["K := 3", "T := 2", "clear_sym(K, T)", "K·T →", "K ="],
            &["K := 3", "T := 2", "T := T", "K·T →[syms, K]", "K ="],
        );
        // The older formats have no such function.
        let math = ["K := 3", "clear(K)", "K ="];
        check(false, &math, &math);
    }

    #[test]
    fn an_included_worksheet_may_define_the_name() {
        let text = converted(
            &[
                "include: lib.eqv",
                "math: \"K := K\"",
                "math: \"K·x →\"",
                "math: \"K =\"",
            ],
            |regions| free_symbolic_names(regions, false, &mut ImportReport::default()),
        );
        assert!(!text.contains("K := K"), "{text}");
        assert!(text.contains("K·x →[syms, K]"), "{text}");
    }
}
