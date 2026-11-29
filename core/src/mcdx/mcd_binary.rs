//! Import of legacy unencrypted binary `.mcd` worksheets (`.MCAD 306..310\x0c`).
//!
//! Binary `.mcd` files store a serialized object stream whose classes (`TextRegion`,
//! `eqRegion`, `shpBox`, `CharacterMap`, `tree`) are introduced once with a 32-bit class id
//! and thereafter referenced by a compact variable-length integer. Each math region contains
//! a binary expression tree (`0x40 0x40` node records) using the same node opcodes as `.xmcd`
//! binary plot trees.

use super::mcd::{
    decode_mcd_name, expr_to_body, expr_to_ident, expr_to_program_stmt, expr_to_target,
    extract_for_header, strip_parens, unwrap_range_parens,
};
use super::{round2, ImportError, ImportReport, Imported, Placement};
use crate::ast::{
    Arg, BinaryOp, BoundGlyph, Bounds, Branch, BranchKind, Expr, ExprKind, Ident, ImagUnit, Name,
    Span, Statement, StatementKind, Stmt, StmtKind, Tail,
};
use crate::graph::Region;
use crate::layout::{PageSetup, TextRegion};
use crate::plot::{AxisLimit, PlotAxis, PlotRegion, PlotSpec, PlotTrace};
use crate::project::{CalculationSettings, DocumentId, DocumentRegion, ProjectDocument};
use crate::richtext::{Paragraph, RichText, Run, TextRun};
use crate::syntax::{parse_statement, print_statement};
use crate::worksheet_writer::write_document;
use std::collections::HashSet;
use std::sync::Arc;

/// Pixels (96 DPI) to points (72 DPI).
const PX_TO_PT: f64 = 0.75;

const RIGHT: u8 = 0x80;
const NAME_LEAF: u8 = 0x24;

const KIND_EQ_ROOT: u16 = 0x700d;
const KIND_PAIR: u16 = 0xc19f;
const KIND_LEAF: u16 = 0x0f02;
const KIND_STR: u16 = 0x0f5a;
const KIND_EMPTY: u16 = 0x0f00;
const KIND_SEQUENCE: u16 = 0xc30a;
const KIND_PARENS: u16 = 0x708e;
const KIND_CALL: u16 = 0xce12;
const KIND_MATRIX: u16 = 0xc130;
const KIND_PROGRAM: u16 = 0xf2c7;
const KIND_LOCAL_DEF: u16 = 0xf548;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RawRegionKind {
    Text,
    Eq,
}

#[derive(Debug, Clone)]
struct RawRegion {
    kind: RawRegionKind,
    start: usize,
    body_start: usize,
    left_px: i32,
    top_px: i32,
    right_px: i32,
    region_id: u32,
}

#[derive(Debug)]
struct BinTreeNode {
    kind: u16,
    rel: u8,
    text: Option<String>,
    /// Optional trailing `(rows, cols)` hint captured after a leaf inside a matrix cell.
    matrix_hint: Option<(usize, usize)>,
    left: Option<usize>,
    right: Option<usize>,
}

struct BinTree {
    nodes: Vec<BinTreeNode>,
    root: usize,
}

/// Encodes an object/class/node id in the binary `.mcd` varint format:
/// - `0..0x40`: 1 byte
/// - `0x40..0x4000`: 2 bytes (`0x40 | (v >> 8)`, `v & 0xff`)
/// - `0x4000..`: 3 bytes (`0x80 | (v >> 16)`, `(v >> 8) & 0xff`, `v & 0xff`)
fn encode_varint(v: usize) -> Vec<u8> {
    if v < 0x40 {
        vec![v as u8]
    } else if v < 0x4000 {
        vec![0x40 + ((v >> 8) as u8), (v & 0xff) as u8]
    } else {
        vec![
            0x80 + ((v >> 16) as u8),
            ((v >> 8) & 0xff) as u8,
            (v & 0xff) as u8,
        ]
    }
}

fn decode_varint(data: &[u8], i: usize) -> Option<(usize, usize)> {
    let b = *data.get(i)? as usize;
    if b < 0x40 {
        Some((b, i + 1))
    } else if b < 0x80 {
        let lo = *data.get(i + 1)? as usize;
        Some((((b - 0x40) << 8) | lo, i + 2))
    } else {
        let mid = *data.get(i + 1)? as usize;
        let lo = *data.get(i + 2)? as usize;
        Some((((b - 0x80) << 16) | (mid << 8) | lo, i + 3))
    }
}

fn find_bytes(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || from >= haystack.len() {
        return None;
    }
    haystack[from..]
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|p| from + p)
}

fn read_i32_le(data: &[u8], off: usize) -> Option<i32> {
    let slice = data.get(off..off + 4)?;
    Some(i32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_u32_le(data: &[u8], off: usize) -> Option<u32> {
    let slice = data.get(off..off + 4)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

/// Finds the 32-bit class id assigned to `class_name` on its first serialized occurrence.
fn find_class_id(data: &[u8], class_name: &[u8]) -> Option<(usize, usize)> {
    let mut pat = Vec::with_capacity(class_name.len() + 1);
    pat.push(class_name.len() as u8);
    pat.extend_from_slice(class_name);
    let pos = find_bytes(data, &pat, 0)?;
    let id = read_u32_le(data, pos + pat.len() + 6)? as usize;
    Some((pos, id))
}

fn parse_shp_box_header(data: &[u8], box_after: usize) -> Option<(i32, i32, i32, u32)> {
    // 8 x i32: left, top, right, bottom, align_x, align_y, reserved, region_id
    let left = read_i32_le(data, box_after)?;
    let top = read_i32_le(data, box_after + 4)?;
    let right = read_i32_le(data, box_after + 8)?;
    let region_id = read_u32_le(data, box_after + 28)?;
    if !(-2000..=50_000).contains(&left) || !(-2000..=500_000).contains(&top) {
        return None;
    }
    Some((left, top, right, region_id))
}

fn collect_raw_regions(data: &[u8]) -> Vec<RawRegion> {
    let Some((_, box_id)) = find_class_id(data, b"shpBox") else {
        return Vec::new();
    };
    let mut box_pat = vec![0x01];
    box_pat.extend_from_slice(&encode_varint(box_id));

    let mut out = Vec::new();

    for (class_name, kind) in [
        (&b"TextRegion"[..], RawRegionKind::Text),
        (&b"eqRegion"[..], RawRegionKind::Eq),
    ] {
        let Some((first_pos, class_id)) = find_class_id(data, class_name) else {
            continue;
        };
        // First occurrence: either followed by literal `shpBox` or by `01 <box_id>`.
        if let Some(shp_pos) = find_bytes(data, b"\x06shpBox", first_pos) {
            if shp_pos < first_pos + 80 {
                // After `\x06shpBox` + 6 bytes + 4 bytes class id = 17 bytes
                let box_after = shp_pos + 7 + 10;
                if let Some((left_px, top_px, right_px, region_id)) =
                    parse_shp_box_header(data, box_after)
                {
                    out.push(RawRegion {
                        kind,
                        start: first_pos,
                        body_start: box_after + 32,
                        left_px,
                        top_px,
                        right_px,
                        region_id,
                    });
                }
            }
        } else if let Some(bp) = find_bytes(data, &box_pat, first_pos) {
            if bp < first_pos + 40 {
                let box_after = bp + box_pat.len();
                if let Some((left_px, top_px, right_px, region_id)) =
                    parse_shp_box_header(data, box_after)
                {
                    out.push(RawRegion {
                        kind,
                        start: first_pos,
                        body_start: box_after + 32,
                        left_px,
                        top_px,
                        right_px,
                        region_id,
                    });
                }
            }
        }

        // Subsequent occurrences: `<class_id_varint> 0x01 <box_id_varint>`
        let mut pat = encode_varint(class_id);
        pat.extend_from_slice(&box_pat);
        let mut i = first_pos + class_name.len();
        while let Some(pos) = find_bytes(data, &pat, i) {
            let box_after = pos + pat.len();
            if let Some((left_px, top_px, right_px, region_id)) =
                parse_shp_box_header(data, box_after)
            {
                out.push(RawRegion {
                    kind,
                    start: pos,
                    body_start: box_after + 32,
                    left_px,
                    top_px,
                    right_px,
                    region_id,
                });
            }
            i = pos + pat.len();
        }
    }

    out.sort_by_key(|r| r.start);
    out
}

/// Imports an unencrypted binary `.mcd` worksheet held in memory.
pub(super) fn import_binary_mcd(bytes: &[u8], _name: &str) -> Result<Imported, ImportError> {
    let raw_regions = collect_raw_regions(bytes);
    let char_map_id = find_class_id(bytes, b"CharacterMap").map(|(_, id)| id);
    let mut report = ImportReport::default();
    let page = PageSetup::default();
    let mut regions: Vec<DocumentRegion> = Vec::new();
    let mut used_ids: HashSet<String> = HashSet::new();
    let mut next_id: u32 = 1;

    for (idx, raw) in raw_regions.iter().enumerate() {
        let end = raw_regions
            .get(idx + 1)
            .map(|r| r.start)
            .unwrap_or(bytes.len());
        if raw.body_start >= end {
            continue;
        }
        let chunk = &bytes[raw.body_start..end];
        report.regions_total += 1;

        let id = alloc_region_id(raw.region_id, &mut next_id, &mut used_ids);
        let placed = place_px(&page, raw.left_px, raw.top_px);

        match raw.kind {
            RawRegionKind::Text => {
                let text = extract_binary_text(chunk, char_map_id);
                let width_pt = if raw.right_px > raw.left_px {
                    let w = round2(((raw.right_px - raw.left_px) as f64) * PX_TO_PT);
                    (24.0..=600.0).contains(&w).then_some(w)
                } else {
                    None
                };
                let paragraphs: Vec<Paragraph> = text
                    .split('\n')
                    .map(|p| Paragraph {
                        style: Default::default(),
                        align: Default::default(),
                        runs: if p.is_empty() {
                            Vec::new()
                        } else {
                            vec![Run::Text(TextRun {
                                text: p.to_owned(),
                                ..TextRun::default()
                            })]
                        },
                    })
                    .collect();
                let rich = RichText(if paragraphs.is_empty() {
                    vec![Paragraph::default()]
                } else {
                    paragraphs
                });
                regions.push(DocumentRegion::Text(TextRegion {
                    id,
                    page: placed.page,
                    x: placed.x,
                    y: placed.y,
                    enabled: true,
                    width: width_pt,
                    full_width: false,
                    background: None,
                    language: None,
                    text: rich.print(),
                }));
                report.regions_imported += 1;
            }
            RawRegionKind::Eq => {
                // Skip embedded 2D/3D plots or components inside eqRegion if no 700d root.
                if find_bytes(chunk, &[0x40, 0x40, 0x0d, 0x70], 0).is_none() {
                    if find_bytes(chunk, b"d2_graph_format", 0).is_some()
                        || find_bytes(chunk, &[0x40, 0x40, 0x19, 0xc1], 0).is_some()
                    {
                        report.issue(
                            "plot-not-imported",
                            Some(&id),
                            "plot region in binary .mcd was not imported",
                        );
                    } else {
                        report.issue(
                            "math-unsupported",
                            Some(&id),
                            "equation region has no expression tree",
                        );
                    }
                    continue;
                }
                match parse_binary_tree(chunk) {
                    Ok(tree) => {
                        if let Some(plot) = try_tree_to_xy_plot(&tree) {
                            regions.push(DocumentRegion::Plot(Box::new(PlotRegion {
                                id,
                                page: placed.page,
                                x: placed.x,
                                y: placed.y,
                                enabled: true,
                                plot,
                                view: None,
                            })));
                            report.regions_imported += 1;
                            continue;
                        }
                        match tree_to_statement(&tree) {
                            Ok(stmt) => {
                                let printed = print_statement(&stmt);
                                match parse_statement(&printed) {
                                    Ok(validated) => {
                                        regions.push(DocumentRegion::Math(Box::new(Region {
                                            id,
                                            page: placed.page,
                                            x: placed.x,
                                            y: placed.y,
                                            enabled: true,
                                            statement: Arc::new(validated),
                                        })));
                                        report.regions_imported += 1;
                                    }
                                    Err(err) => {
                                        report.issue(
                                            "math-unsupported",
                                            Some(&id),
                                            format!(
                                                "math expression could not be represented ({err})"
                                            ),
                                        );
                                    }
                                }
                            }
                            Err(reason) => {
                                report.issue(
                                    "math-unsupported",
                                    Some(&id),
                                    format!("math expression was not imported ({reason})"),
                                );
                            }
                        }
                    }
                    Err(reason) => {
                        report.issue(
                            "math-unsupported",
                            Some(&id),
                            format!("math expression was not imported ({reason})"),
                        );
                    }
                }
            }
        }
    }

    let document = ProjectDocument {
        id: DocumentId::new("Imported.eqv").expect("a plain file name is a valid id"),
        content_hash: "import".into(),
        settings: CalculationSettings::default(),
        environment: None,
        page,
        result_formats: Default::default(),
        numeric_options: Default::default(),
        math_breaks: Default::default(),
        resources: crate::image::Resources::new(),
        assets: Default::default(),
        page_breaks: Vec::new(),
        regions: regions.into_iter().map(Arc::new).collect(),
    };

    let text = write_document(&document).map_err(|e| ImportError::Write(e.to_string()))?;
    let text = crate::worksheet_file::rebind_plain_names(&text).map_err(ImportError::Write)?;
    Ok(Imported { text, report })
}

fn alloc_region_id(raw_id: u32, next_id: &mut u32, used: &mut HashSet<String>) -> String {
    if raw_id > 0 && raw_id < 1_000_000 {
        let candidate = format!("r{raw_id}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
    }
    loop {
        let candidate = format!("r{}", *next_id);
        *next_id += 1;
        if used.insert(candidate.clone()) {
            return candidate;
        }
    }
}

fn place_px(page: &PageSetup, left_px: i32, top_px: i32) -> Placement {
    let x_pt = (left_px.max(0) as f64) * PX_TO_PT;
    let y_pt = (top_px.max(0) as f64) * PX_TO_PT;
    let content_h = page.content_height().max(72.0);
    let page_idx = (y_pt / content_h).floor() as u32;
    Placement {
        page: page_idx + 1,
        x: round2(page.margins.left + x_pt),
        y: round2(page.margins.top + (y_pt - (page_idx as f64) * content_h)),
    }
}

/// Extracts plain text from a `TextRegion` body's `CharacterMap`.
fn extract_binary_text(chunk: &[u8], char_map_id: Option<usize>) -> String {
    // First TextRegion has literal `RangeMap` + 10 bytes + length + text.
    if let Some(rm) = find_bytes(chunk, b"\x08RangeMap", 0) {
        let len_off = rm + 9 + 10;
        if let Some(s) = read_len_prefixed_text(chunk, len_off) {
            return s;
        }
    }
    // Subsequent TextRegions have `0x01 <char_map_id_varint> <len> <text>`.
    if let Some(cm_id) = char_map_id {
        let mut pat = vec![0x01];
        pat.extend_from_slice(&encode_varint(cm_id));
        if let Some(pos) = find_bytes(chunk, &pat, 0) {
            let len_off = pos + pat.len();
            if let Some(s) = read_len_prefixed_text(chunk, len_off) {
                return s;
            }
        }
    }
    String::new()
}

fn read_len_prefixed_text(data: &[u8], off: usize) -> Option<String> {
    let first = *data.get(off)? as usize;
    let (len, start) = if first == 0xff {
        let lo = *data.get(off + 1)? as usize;
        let hi = *data.get(off + 2)? as usize;
        (lo | (hi << 8), off + 3)
    } else {
        (first, off + 1)
    };
    let raw = data.get(start..start + len)?;
    let mut out = String::with_capacity(len);
    for &b in raw {
        match b {
            b'\r' => out.push('\n'),
            b'\n' => {}
            b'\t' => out.push('\t'),
            0x20..=0x7e | 0xa0..=0xff => out.push(b as char),
            _ => {}
        }
    }
    Some(out)
}

// ---- Binary expression tree parser -----------------------------------------------------------

fn parse_binary_tree(chunk: &[u8]) -> Result<BinTree, String> {
    let rpos =
        find_bytes(chunk, &[0x40, 0x40, 0x0d, 0x70], 0).ok_or("expression tree has no root")?;
    // Step back over the root node's varint id (1, 2, or 3 bytes).
    let start = if rpos >= 2 && chunk[rpos - 2] >= 0x80 {
        rpos - 3
    } else if rpos >= 2 && (0x40..0x80).contains(&chunk[rpos - 2]) {
        rpos - 2
    } else if rpos >= 1 {
        rpos - 1
    } else {
        return Err("truncated root node".into());
    };

    let mut ids: Vec<usize> = Vec::new();
    let mut parents: Vec<usize> = Vec::new();
    let mut nodes: Vec<BinTreeNode> = Vec::new();
    let mut i = start;

    while let Some((id, after_id)) = decode_varint(chunk, i) {
        if chunk.get(after_id..after_id + 2) != Some(&[0x40, 0x40]) {
            break;
        }
        let k = after_id + 2;
        let (Some(&lo), Some(&hi), Some(&rel)) = (chunk.get(k), chunk.get(k + 1), chunk.get(k + 4))
        else {
            break;
        };
        let kind = u16::from_le_bytes([lo, hi]);
        let (parent, mut j) = decode_varint(chunk, k + 5).ok_or("truncated tree record")?;
        let mut text = None;
        let mut matrix_hint = None;

        if kind == KIND_LEAF || kind == KIND_STR {
            j += 2;
            let first = *chunk.get(j).ok_or("truncated leaf")?;
            let second = *chunk.get(j + 1).ok_or("truncated leaf")?;
            let n = if (kind == KIND_STR || rel & 0x3f == NAME_LEAF)
                && second.wrapping_add(1) == first
            {
                j += 2;
                second as usize
            } else {
                let n = *chunk.get(j + 2).ok_or("truncated number leaf")?;
                j += 3;
                n as usize
            };
            let raw = chunk.get(j..j + n).ok_or("truncated leaf text")?;
            text = Some(raw.iter().map(|&b| b as char).collect());
            j += n;
            // Matrix cells are followed by `<u32 cols_or_count> <u8 rows> <u8 cols>`.
            if let Some(tail) = chunk.get(j..j + 6) {
                let rows = tail[4] as usize;
                let cols = tail[5] as usize;
                if rows >= 1 && cols >= 1 && rows <= 200 && cols <= 200 {
                    matrix_hint = Some((rows, cols));
                }
            }
        }

        ids.push(id);
        parents.push(parent);
        nodes.push(BinTreeNode {
            kind,
            rel,
            text,
            matrix_hint,
            left: None,
            right: None,
        });

        let mut next_pat = encode_varint(id + 1);
        next_pat.extend_from_slice(&[0x40, 0x40]);
        match find_bytes(chunk, &next_pat, j) {
            Some(next_pos) => i = next_pos,
            None => break,
        }
    }

    for index in 0..nodes.len() {
        if let Some(parent) = ids[..index].iter().rposition(|id| *id == parents[index]) {
            if nodes[index].rel & RIGHT != 0 {
                nodes[parent].right = Some(index);
            } else {
                nodes[parent].left = Some(index);
            }
        }
    }

    let root = nodes
        .iter()
        .position(|n| n.kind == KIND_EQ_ROOT)
        .ok_or("expression tree has no root")?;
    Ok(BinTree { nodes, root })
}

// ---- Tree to Equavela AST --------------------------------------------------------------------

fn tree_to_statement(tree: &BinTree) -> Result<Statement, String> {
    let top = tree.nodes[tree.root]
        .right
        .or(tree.nodes[tree.root].left)
        .ok_or("empty expression tree")?;
    let node = &tree.nodes[top];
    match node.kind {
        // Define `:=`
        0xc10b => {
            let lhs = node_to_expr(tree, node.left)?;
            let rhs_node = node.right.ok_or("missing define rhs")?;
            let (rhs, tail) = if tree.nodes[rhs_node].kind == 0xc18c {
                // `x := expr =`
                let eval_n = &tree.nodes[rhs_node];
                let val = unwrap_range_parens(node_to_expr(tree, eval_n.left)?);
                let unit = extract_eval_unit(tree, eval_n.right)?;
                (val, Some(Tail::Eval { unit }))
            } else {
                (
                    unwrap_range_parens(node_to_expr(tree, Some(rhs_node))?),
                    None,
                )
            };
            let target = expr_to_target(lhs)?;
            Ok(Statement::synth(StatementKind::Define {
                target,
                rhs,
                tail,
            }))
        }
        // Global define `≡`
        0xc11b => {
            let lhs = node_to_expr(tree, node.left)?;
            let rhs = unwrap_range_parens(node_to_expr(tree, node.right)?);
            let target = expr_to_target(lhs)?;
            Ok(Statement::synth(StatementKind::GlobalDefine {
                target,
                rhs,
            }))
        }
        // Numeric evaluation `=`
        0xc18c => {
            let expr = node_to_expr(tree, node.left)?;
            let unit = extract_eval_unit(tree, node.right)?;
            Ok(Statement::synth(StatementKind::Evaluate { expr, unit }))
        }
        _ => {
            let expr = node_to_expr(tree, Some(top))?;
            Ok(Statement::synth(StatementKind::ExprRegion { expr }))
        }
    }
}

fn extract_eval_unit(tree: &BinTree, right: Option<usize>) -> Result<Option<Expr>, String> {
    let Some(idx) = right else {
        return Ok(None);
    };
    let n = &tree.nodes[idx];
    // `0xc496` wraps `(0x0f2b cached_result, unit_or_empty)`.
    let unit_idx = if n.kind == 0xc496 { n.right } else { Some(idx) };
    let Some(u) = unit_idx else {
        return Ok(None);
    };
    if tree.nodes[u].kind == KIND_EMPTY || tree.nodes[u].kind == 0x0f2b {
        return Ok(None);
    }
    Ok(Some(node_to_expr(tree, Some(u))?))
}

fn collect_sequence(tree: &BinTree, index: usize, out: &mut Vec<usize>) {
    if tree.nodes[index].kind == KIND_SEQUENCE {
        if let Some(l) = tree.nodes[index].left {
            collect_sequence(tree, l, out);
        }
        if let Some(r) = tree.nodes[index].right {
            collect_sequence(tree, r, out);
        }
    } else {
        out.push(index);
    }
}

fn collect_matrix_cells(tree: &BinTree, index: usize, out: &mut Vec<usize>) {
    if tree.nodes[index].kind == KIND_MATRIX {
        if let Some(l) = tree.nodes[index].left {
            collect_matrix_cells(tree, l, out);
        }
        if let Some(r) = tree.nodes[index].right {
            out.push(r);
        }
    } else if tree.nodes[index].kind != KIND_EMPTY {
        out.push(index);
    }
}

fn find_matrix_hint(tree: &BinTree, index: usize) -> Option<(usize, usize)> {
    let n = &tree.nodes[index];
    if let Some(h) = n.matrix_hint {
        return Some(h);
    }
    if let Some(r) = n.right {
        if let Some(h) = find_matrix_hint(tree, r) {
            return Some(h);
        }
    }
    if let Some(l) = n.left {
        if let Some(h) = find_matrix_hint(tree, l) {
            return Some(h);
        }
    }
    None
}

fn collect_program_lines(tree: &BinTree, index: usize, out: &mut Vec<usize>) {
    if tree.nodes[index].kind == KIND_PROGRAM {
        if let Some(l) = tree.nodes[index].left {
            collect_program_lines(tree, l, out);
        }
        if let Some(r) = tree.nodes[index].right {
            collect_program_lines(tree, r, out);
        }
    } else {
        out.push(index);
    }
}

fn node_to_expr(tree: &BinTree, index: Option<usize>) -> Result<Expr, String> {
    let idx = index.ok_or("missing operand")?;
    let node = &tree.nodes[idx];
    let bin = |op: BinaryOp| -> Result<Expr, String> {
        let left = node_to_expr(tree, node.left)?;
        let right = node_to_expr(tree, node.right)?;
        Ok(Expr::synth(ExprKind::binary(op, left, right, false)))
    };

    match node.kind {
        KIND_LEAF => {
            let text = node.text.as_deref().unwrap_or("").trim();
            if node.rel & 0x3f == NAME_LEAF {
                Ok(Expr::synth(ExprKind::Ident {
                    name: decode_mcd_name(text),
                }))
            } else if let Some(digits) = text.strip_suffix(['i', 'j']) {
                let symbol = if text.ends_with('j') {
                    ImagUnit::J
                } else {
                    ImagUnit::I
                };
                let mut digits = if digits.is_empty() {
                    "1".to_owned()
                } else {
                    digits.to_owned()
                };
                if digits.ends_with('.') {
                    digits.push('0');
                }
                Ok(Expr::synth(ExprKind::Imag {
                    text: digits,
                    symbol,
                }))
            } else {
                let mut num = text.to_owned();
                if num.ends_with('.') {
                    num.push('0');
                }
                Ok(Expr::synth(ExprKind::Num { text: num }))
            }
        }
        KIND_STR => Ok(Expr::synth(ExprKind::Str {
            text: node.text.clone().unwrap_or_default(),
        })),
        KIND_EMPTY => Ok(Expr::synth(ExprKind::Placeholder)),
        KIND_PARENS => node_to_expr(tree, node.right.or(node.left)),
        KIND_CALL => {
            let callee = node_to_expr(tree, node.left)?;
            let mut arg_ids = Vec::new();
            if let Some(r) = node.right {
                let inner = if tree.nodes[r].kind == KIND_PARENS {
                    tree.nodes[r].right.or(tree.nodes[r].left)
                } else {
                    Some(r)
                };
                if let Some(inner) = inner {
                    collect_sequence(tree, inner, &mut arg_ids);
                }
            }
            let mut args = Vec::with_capacity(arg_ids.len());
            for a in arg_ids {
                args.push(Arg::Expr {
                    expr: unwrap_range_parens(node_to_expr(tree, Some(a))?),
                });
            }
            Ok(Expr::synth(ExprKind::Call {
                callee: Box::new(callee),
                args,
            }))
        }
        KIND_MATRIX => {
            let mut cell_ids = Vec::new();
            collect_matrix_cells(tree, idx, &mut cell_ids);
            let n = cell_ids.len();
            let (rows, cols) = cell_ids
                .iter()
                .find_map(|&c| find_matrix_hint(tree, c))
                .filter(|&(r, c)| r * c == n)
                .unwrap_or((n.max(1), 1));
            let mut col_major = Vec::with_capacity(n);
            for c in cell_ids {
                col_major.push(node_to_expr(tree, Some(c))?);
            }
            let mut row_major = Vec::with_capacity(rows * cols);
            for r in 0..rows {
                for c in 0..cols {
                    let pos = c * rows + r;
                    row_major.push(
                        col_major
                            .get(pos)
                            .cloned()
                            .unwrap_or_else(|| Expr::synth(ExprKind::Num { text: "0".into() })),
                    );
                }
            }
            Ok(Expr::synth(ExprKind::Matrix {
                rows,
                cols,
                cells: row_major,
            }))
        }
        KIND_PROGRAM => {
            let mut line_ids = Vec::new();
            collect_program_lines(tree, idx, &mut line_ids);
            let mut body = Vec::with_capacity(line_ids.len());
            for l in line_ids {
                let e = node_to_expr(tree, Some(l))?;
                body.push(expr_to_program_stmt(e));
            }
            Ok(Expr::synth(ExprKind::Program { body }))
        }
        KIND_LOCAL_DEF | 0xf5c8 => {
            let target = expr_to_target(node_to_expr(tree, node.left)?)?;
            let rhs = unwrap_range_parens(node_to_expr(tree, node.right)?);
            Ok(Expr::synth(ExprKind::Program {
                body: vec![Stmt::synth(StmtKind::LocalDef { target, rhs })],
            }))
        }
        // `for`: left = body, right = `localDef(var, range)`
        0xfecf => {
            let body = expr_to_body(node_to_expr(tree, node.left)?);
            let header = node_to_expr(tree, node.right)?;
            let (var, source) = extract_for_header(header);
            Ok(Expr::synth(ExprKind::Program {
                body: vec![Stmt::synth(StmtKind::For { var, source, body })],
            }))
        }
        // `if`: left = body, right = cond
        0xfe49 => {
            let body = expr_to_body(node_to_expr(tree, node.left)?);
            let cond = node_to_expr(tree, node.right)?;
            Ok(Expr::synth(ExprKind::Program {
                body: vec![Stmt::synth(StmtKind::If {
                    branches: vec![Branch {
                        kind: BranchKind::If,
                        cond,
                        body,
                        span: Span::default(),
                    }],
                    else_body: None,
                })],
            }))
        }
        // `while`: left = body, right = cond
        0xfeca => {
            let body = expr_to_body(node_to_expr(tree, node.left)?);
            let cond = node_to_expr(tree, node.right)?;
            Ok(Expr::synth(ExprKind::Program {
                body: vec![Stmt::synth(StmtKind::While { cond, body })],
            }))
        }
        // `otherwise`
        0x7dce => node_to_expr(tree, node.left.or(node.right)),
        // Unary / arithmetic / relational
        0x4b95 => Ok(Expr::synth(ExprKind::Neg {
            expr: Box::new(node_to_expr(tree, node.right.or(node.left))?),
        })),
        0xc789 => bin(BinaryOp::Add),
        0xc788 | 0xc736 => bin(BinaryOp::Sub),
        0xca06 => bin(BinaryOp::Mul),
        0xfb07 | 0xcb07 => bin(BinaryOp::Div),
        0xca5f => bin(BinaryOp::InlineDiv),
        0xfc05 | 0xcc05 => bin(BinaryOp::Pow),
        0xca32 => bin(BinaryOp::Cross),
        0xc529 => bin(BinaryOp::Lt),
        0xc528 => bin(BinaryOp::Gt),
        0xc52e => bin(BinaryOp::Le),
        0xc52d => bin(BinaryOp::Ge),
        0xc538 => bin(BinaryOp::Ne),
        0xc52c => bin(BinaryOp::Eq),
        0xc4e0 => bin(BinaryOp::And),
        0xc217 => {
            let left = node_to_expr(tree, node.left)?;
            let last = node_to_expr(tree, node.right)?;
            // `a, b .. c` has a sequence on the left.
            let (first, second) = if let Some(l_idx) = node.left {
                if tree.nodes[l_idx].kind == KIND_SEQUENCE {
                    let mut seq = Vec::new();
                    collect_sequence(tree, l_idx, &mut seq);
                    if seq.len() >= 2 {
                        (
                            node_to_expr(tree, Some(seq[0]))?,
                            Some(Box::new(node_to_expr(tree, Some(seq[1]))?)),
                        )
                    } else {
                        (left, None)
                    }
                } else {
                    (left, None)
                }
            } else {
                (left, None)
            };
            Ok(Expr::synth(ExprKind::Range {
                first: Box::new(first),
                second,
                last: Box::new(last),
            }))
        }
        0xfd04 => {
            let base = node_to_expr(tree, node.left)?;
            let mut idx_ids = Vec::new();
            if let Some(r) = node.right {
                collect_sequence(tree, r, &mut idx_ids);
            }
            let mut indices = Vec::with_capacity(idx_ids.len());
            for i_id in idx_ids {
                indices.push(unwrap_range_parens(node_to_expr(tree, Some(i_id))?));
            }
            Ok(Expr::synth(ExprKind::Index {
                base: Box::new(base),
                indices,
            }))
        }
        0xfd34 => Ok(Expr::synth(ExprKind::Column {
            base: Box::new(node_to_expr(tree, node.left)?),
            index: Box::new(unwrap_range_parens(node_to_expr(tree, node.right)?)),
        })),
        0x8cb1 => Ok(Expr::synth(ExprKind::Vectorize {
            expr: Box::new(node_to_expr(tree, node.left.or(node.right))?),
        })),
        0x8cb3 => Ok(Expr::synth(ExprKind::Transpose {
            expr: Box::new(node_to_expr(tree, node.left.or(node.right))?),
        })),
        0x8caa => Ok(Expr::synth(ExprKind::Conj {
            expr: Box::new(node_to_expr(tree, node.left.or(node.right))?),
        })),
        0x8c9e => Ok(Expr::synth(ExprKind::Factorial {
            expr: Box::new(node_to_expr(tree, node.left.or(node.right))?),
        })),
        0x7b9a | 0x4b9a => Ok(Expr::synth(ExprKind::Root {
            index: None,
            radicand: Box::new(node_to_expr(tree, node.right.or(node.left))?),
        })),
        0x7b9d => Ok(Expr::synth(ExprKind::Abs {
            expr: Box::new(node_to_expr(tree, node.right.or(node.left))?),
        })),
        0x4bb7 => Ok(Expr::synth(ExprKind::Sum {
            var: Ident::new(Name::plain("")),
            index: None,
            bounds: None,
            body: Box::new(node_to_expr(tree, node.right.or(node.left))?),
        })),
        0xfed0 => Ok(Expr::synth(ExprKind::Root {
            index: Some(Box::new(node_to_expr(tree, node.left)?)),
            radicand: Box::new(node_to_expr(tree, node.right)?),
        })),
        // 1st derivative: left = var, right = body
        0xf924 | 0xc924 => {
            let var = expr_to_ident(node_to_expr(tree, node.left)?);
            let body = node_to_expr(tree, node.right)?;
            Ok(Expr::synth(ExprKind::Deriv {
                var,
                var_expr: None,
                order: None,
                body: Box::new(body),
            }))
        }
        // Nth derivative: left = order, right = PAIR(var, body)
        0xf93e => {
            let order = node_to_expr(tree, node.left)?;
            let (var, body) = unpack_pair(tree, node.right)?;
            Ok(Expr::synth(ExprKind::Deriv {
                var: expr_to_ident(var),
                var_expr: None,
                order: Some(Box::new(order)),
                body: Box::new(body),
            }))
        }
        // Bounded sum `0xf940` / bounded prod `0xf941` / definite integral `0xf925`:
        // left = PAIR(lo, hi), right = PAIR(var, body)
        0xf940 | 0xf941 | 0xf925 => {
            let (lo, hi) = unpack_pair(tree, node.left)?;
            let (var_expr, body) = unpack_pair(tree, node.right)?;
            let var = expr_to_ident(var_expr);
            let bounds = Some(Bounds {
                lo: Box::new(strip_parens(lo)),
                hi: Box::new(strip_parens(hi)),
                glyph: if node.kind == 0xf925 {
                    BoundGlyph::In
                } else {
                    BoundGlyph::Equals
                },
            });
            match node.kind {
                0xf940 => Ok(Expr::synth(ExprKind::Sum {
                    var,
                    index: None,
                    bounds,
                    body: Box::new(body),
                })),
                0xf941 => Ok(Expr::synth(ExprKind::Prod {
                    var,
                    index: None,
                    bounds,
                    body: Box::new(body),
                })),
                _ => Ok(Expr::synth(ExprKind::Integral {
                    var,
                    bounds,
                    domain: None,
                    algorithm: None,
                    body: Box::new(body),
                })),
            }
        }
        // Range sum `0xc911`: left = var, right = body
        0xc911 => {
            let var = expr_to_ident(node_to_expr(tree, node.left)?);
            let body = node_to_expr(tree, node.right)?;
            Ok(Expr::synth(ExprKind::Sum {
                var,
                index: None,
                bounds: None,
                body: Box::new(body),
            }))
        }
        other => Err(format!("unknown binary operator `0x{other:04x}`")),
    }
}

fn unpack_pair(tree: &BinTree, index: Option<usize>) -> Result<(Expr, Expr), String> {
    let idx = index.ok_or("missing pair node")?;
    let n = &tree.nodes[idx];
    if n.kind == KIND_PAIR {
        Ok((node_to_expr(tree, n.left)?, node_to_expr(tree, n.right)?))
    } else {
        Err(format!("expected pair node, got `0x{:04x}`", n.kind))
    }
}

/// Converts a `0xc119` 2D XY plot expression tree inside a binary `.mcd` `eqRegion`
/// into an Equavela [`PlotSpec`].
fn try_tree_to_xy_plot(tree: &BinTree) -> Option<PlotSpec> {
    let top = tree.nodes[tree.root].right.or(tree.nodes[tree.root].left)?;
    if tree.nodes[top].kind != 0xc119 {
        return None;
    }
    let (y_min, y_max, y_exprs) = unpack_plot_axis(tree, tree.nodes[top].left)?;
    let (x_min, x_max, x_exprs) = unpack_plot_axis(tree, tree.nodes[top].right)?;
    if y_exprs.is_empty() {
        return None;
    }
    let mut spec = PlotSpec::new_xy();
    spec.axes.x = PlotAxis {
        min: x_min,
        max: x_max,
        ..spec.axes.x
    };
    spec.axes.y = PlotAxis {
        min: y_min,
        max: y_max,
        ..spec.axes.y
    };
    let template = spec.traces.pop()?;
    for (idx, y_src) in y_exprs.into_iter().enumerate() {
        let x_src = x_exprs
            .get(idx)
            .or_else(|| x_exprs.first())
            .cloned()
            .unwrap_or_default();
        let mut trace = PlotTrace {
            id: format!("trace-{}", idx + 1),
            x: x_src,
            y: y_src,
            ..template.clone()
        };
        trace.z.clear();
        spec.traces.push(trace);
    }
    Some(spec)
}

fn unpack_plot_axis(
    tree: &BinTree,
    axis_idx: Option<usize>,
) -> Option<(Option<AxisLimit>, Option<AxisLimit>, Vec<String>)> {
    let idx = axis_idx?;
    let n = &tree.nodes[idx];
    if n.kind != KIND_PAIR {
        return None;
    }
    // Left is limits pair (max, min) or nested pair; right is expression or sequence.
    let (mut max_lim, mut min_lim) = (None, None);
    if let Some(l) = n.left {
        let ln = &tree.nodes[l];
        if ln.kind == KIND_PAIR {
            max_lim = plot_limit_from_node(tree, ln.left);
            min_lim = plot_limit_from_node(tree, ln.right);
        }
    }
    let mut exprs = Vec::new();
    if let Some(r) = n.right {
        let mut seq = Vec::new();
        collect_sequence(tree, r, &mut seq);
        for s in seq {
            if tree.nodes[s].kind == KIND_EMPTY {
                exprs.push(String::new());
            } else if let Ok(expr) = node_to_expr(tree, Some(s)) {
                let src = print_statement(&Statement::synth(StatementKind::ExprRegion { expr }));
                if parse_statement(&src).is_ok() {
                    exprs.push(src);
                } else {
                    exprs.push(String::new());
                }
            }
        }
    }
    Some((min_lim, max_lim, exprs))
}

fn plot_limit_from_node(tree: &BinTree, idx: Option<usize>) -> Option<AxisLimit> {
    let i = idx?;
    if tree.nodes[i].kind == KIND_EMPTY || tree.nodes[i].kind == KIND_PAIR {
        return None;
    }
    let expr = node_to_expr(tree, Some(i)).ok()?;
    let src = print_statement(&Statement::synth(StatementKind::ExprRegion { expr }));
    if let Ok(v) = src.trim().parse::<f64>() {
        if v.is_finite() {
            return Some(AxisLimit::Value(v));
        }
    }
    if parse_statement(&src).is_ok() && !src.is_empty() {
        Some(AxisLimit::Expression(src))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use crate::mcdx::import_mcd_bytes;

    #[test]
    fn imports_synthetic_binary_mcd_text_and_math_regions() {
        // Minimal synthetic binary `.mcd` with one TextRegion ("Hello") and one eqRegion (`x := 2`).
        let mut buf: Vec<u8> = Vec::new();
        buf.extend_from_slice(b".MCAD 308000000\x0c\x00\x00");
        // TextRegion class (id 0x2a) + shpBox class (id 0x55) + 8 x i32 coords (left=24, top=20, right=120, id=3)
        buf.push(10);
        buf.extend_from_slice(b"TextRegion");
        buf.extend_from_slice(&[2, 0, 0, 0, 0, 0]);
        buf.extend_from_slice(&0x2au32.to_le_bytes());
        buf.push(6);
        buf.extend_from_slice(b"shpBox");
        buf.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
        buf.extend_from_slice(&0x55u32.to_le_bytes());
        for v in [24i32, 20, 120, 40, 24, 36, 0, 3] {
            buf.extend_from_slice(&v.to_le_bytes());
        }
        buf.push(12);
        buf.extend_from_slice(b"CharacterMap");
        buf.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
        buf.extend_from_slice(&0x2du32.to_le_bytes());
        buf.push(8);
        buf.extend_from_slice(b"RangeMap");
        buf.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0x3b, 0, 0, 0]);
        buf.push(5);
        buf.extend_from_slice(b"Hello");

        // eqRegion class (id 0x42) + 0x01 0x40 0x55 (shpBox ref) + coords (left=24, top=60, id=4)
        buf.push(8);
        buf.extend_from_slice(b"eqRegion");
        buf.extend_from_slice(&[2, 0, 0, 0, 0, 0]);
        buf.extend_from_slice(&0x42u32.to_le_bytes());
        buf.extend_from_slice(&[0x01, 0x40, 0x55]);
        for v in [24i32, 60, 100, 80, 24, 72, 0, 4] {
            buf.extend_from_slice(&v.to_le_bytes());
        }
        // Tree: id=1 root(700d), id=2 define(c10b, parent=1, right), id=3 leaf "x" (parent=2, left), id=4 leaf "2" (parent=2, right)
        buf.extend_from_slice(&[1, 0x40, 0x40, 0x0d, 0x70, 0, 0, 0x00, 0, 0]);
        buf.extend_from_slice(&[2, 0x40, 0x40, 0x0b, 0xc1, 0, 0, 0x80, 1]);
        buf.extend_from_slice(&[3, 0x40, 0x40, 0x02, 0x0f, 0, 0, 0x64, 2, 0, 0, 2, 1, b'x']);
        buf.extend_from_slice(&[
            4, 0x40, 0x40, 0x02, 0x0f, 0, 0, 0xb4, 2, 0, 0, 2, 1, 1, b'2',
        ]);

        let imported = import_mcd_bytes(&buf, "sample_bin.mcd").unwrap();
        assert_eq!(imported.report.regions_total, 2);
        assert_eq!(imported.report.regions_imported, 2);
        assert!(imported.text.contains("Hello"), "{}", imported.text);
        assert!(imported.text.contains("x := 2"), "{}", imported.text);
    }
}
