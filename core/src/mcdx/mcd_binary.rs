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
use super::{round2, widen_texts, ImportError, ImportReport, Imported, Placement, SourceBox};
use crate::ast::{
    Arg, BinaryOp, BoundGlyph, Bounds, Branch, BranchKind, Expr, ExprKind, ImagUnit, Span,
    Statement, StatementKind, Stmt, StmtKind, Tail,
};
use crate::graph::Region;
use crate::layout::{Margins, PageBreak, PageSetup, TextRegion};
use crate::plot::{AxisLimit, PlotAxis, PlotRegion, PlotSpec, PlotTrace};
use crate::project::{CalculationSettings, DocumentId, DocumentRegion, ProjectDocument};
use crate::richtext::{MathRun, Paragraph, ParagraphAlign, ParagraphStyle, RichText, Run, TextRun};
use crate::syntax::{parse_statement, print_statement};
use crate::worksheet_writer::write_document;
use std::collections::{HashMap, HashSet};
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
const KIND_OTHERWISE: u16 = 0x7dce;
const KIND_COMPONENT: u16 = 0xf15e;

/// The size of text that writes no size of its own, in points.
const DEFAULT_TEXT_PT: u32 = 10;

/// The character a text holds where an object is embedded in it.
const EMBED: char = '\u{1}';

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RawRegionKind {
    Text,
    Eq,
    /// A picture: a Windows metafile, not converted.
    Picture,
    PageBreak,
}

#[derive(Debug, Clone)]
struct RawRegion {
    kind: RawRegionKind,
    start: usize,
    body_start: usize,
    left_px: i32,
    top_px: i32,
    right_px: i32,
    bottom_px: i32,
    /// The anchor of the region's first line (pixels): math regions line up, and calculate in
    /// order, by it rather than by the top of their box.
    align_y_px: i32,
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

/// The box of a region: left, top, right, bottom, the anchor of its first line (pixels), and
/// its id.
type ShpBox = (i32, i32, i32, i32, i32, u32);

fn parse_shp_box_header(data: &[u8], box_after: usize) -> Option<ShpBox> {
    // 8 x i32: left, top, right, bottom, align_x, align_y, reserved, region_id
    let left = read_i32_le(data, box_after)?;
    let top = read_i32_le(data, box_after + 4)?;
    let right = read_i32_le(data, box_after + 8)?;
    let bottom = read_i32_le(data, box_after + 12)?;
    let align_y = read_i32_le(data, box_after + 20)?;
    let region_id = read_u32_le(data, box_after + 28)?;
    if !(-2000..=50_000).contains(&left) || !(-2000..=500_000).contains(&top) {
        return None;
    }
    Some((left, top, right, bottom, align_y, region_id))
}

fn collect_raw_regions(data: &[u8]) -> Vec<RawRegion> {
    let Some((_, box_id)) = find_class_id(data, b"shpBox") else {
        return Vec::new();
    };
    let mut box_pat = vec![0x01];
    box_pat.extend_from_slice(&encode_varint(box_id));

    let mut out = Vec::new();

    // The class named before the first region of a kind, and the class whose id the later
    // regions of that kind name: a picture is a `PictureRegion` of class `MetafileRegion`.
    for (class_name, ref_class, kind) in [
        (&b"TextRegion"[..], &b"TextRegion"[..], RawRegionKind::Text),
        (&b"eqRegion"[..], &b"eqRegion"[..], RawRegionKind::Eq),
        (
            &b"PictureRegion"[..],
            &b"MetafileRegion"[..],
            RawRegionKind::Picture,
        ),
        (
            &b"PageBreak"[..],
            &b"PageBreak"[..],
            RawRegionKind::PageBreak,
        ),
    ] {
        let Some((first_pos, _)) = find_class_id(data, class_name) else {
            continue;
        };
        let Some((_, class_id)) =
            find_class_id(data, ref_class).or_else(|| find_class_id(data, class_name))
        else {
            continue;
        };
        // First occurrence: either followed by literal `shpBox` or by `01 <box_id>`.
        if let Some(shp_pos) = find_bytes(data, b"\x06shpBox", first_pos) {
            if shp_pos < first_pos + 80 {
                // After `\x06shpBox` + 6 bytes + 4 bytes class id = 17 bytes
                let box_after = shp_pos + 7 + 10;
                if let Some((left_px, top_px, right_px, bottom_px, align_y_px, region_id)) =
                    parse_shp_box_header(data, box_after)
                {
                    out.push(RawRegion {
                        kind,
                        start: first_pos,
                        body_start: box_after + 32,
                        left_px,
                        top_px,
                        right_px,
                        bottom_px,
                        align_y_px,
                        region_id,
                    });
                }
            }
        } else if let Some(bp) = find_bytes(data, &box_pat, first_pos) {
            if bp < first_pos + 40 {
                let box_after = bp + box_pat.len();
                if let Some((left_px, top_px, right_px, bottom_px, align_y_px, region_id)) =
                    parse_shp_box_header(data, box_after)
                {
                    out.push(RawRegion {
                        kind,
                        start: first_pos,
                        body_start: box_after + 32,
                        left_px,
                        top_px,
                        right_px,
                        bottom_px,
                        align_y_px,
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
            if let Some((left_px, top_px, right_px, bottom_px, align_y_px, region_id)) =
                parse_shp_box_header(data, box_after)
            {
                out.push(RawRegion {
                    kind,
                    start: pos,
                    body_start: box_after + 32,
                    left_px,
                    top_px,
                    right_px,
                    bottom_px,
                    align_y_px,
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
    let mark = tree_mark(bytes);
    let char_map_id = find_class_id(bytes, b"CharacterMap").map(|(_, id)| id);
    let mut report = ImportReport::default();
    let page = PageSetup::default();
    let mut regions: Vec<DocumentRegion> = Vec::new();
    let mut used_ids: HashSet<String> = HashSet::new();
    let mut resources = crate::image::Resources::new();
    let mut next_id: u32 = 1;
    let mut boxes: Vec<SourceBox> = Vec::new();
    let breaks = raw_regions
        .iter()
        .filter(|raw| raw.kind == RawRegionKind::PageBreak);
    let pages = Pages::new(&page, breaks.map(|raw| raw.top_px).collect());
    report.page_breaks = pages.breaks.len();

    let chunk_of = |idx: usize| -> Option<&[u8]> {
        let raw = &raw_regions[idx];
        let end = raw_regions
            .get(idx + 1)
            .map(|r| r.start)
            .unwrap_or(bytes.len());
        (raw.body_start < end).then(|| &bytes[raw.body_start..end])
    };
    let styles = text_styles(bytes);
    let texts: Vec<Option<BinText>> = (0..raw_regions.len())
        .map(|idx| match raw_regions[idx].kind {
            RawRegionKind::Text => chunk_of(idx).and_then(|c| extract_binary_text(c, char_map_id)),
            RawRegionKind::Eq | RawRegionKind::Picture | RawRegionKind::PageBreak => None,
        })
        .collect();
    let inline = inline_math_regions(&raw_regions, &texts);

    for (idx, raw) in raw_regions.iter().enumerate() {
        let Some(chunk) = chunk_of(idx) else {
            continue;
        };
        if inline[idx].is_some() || raw.kind == RawRegionKind::PageBreak {
            // A math run of its text, or the end of a page.
            continue;
        }
        report.regions_total += 1;

        let id = alloc_region_id(raw.region_id, &mut next_id, &mut used_ids);
        // A math region is stored at the anchor of its first line, as the reference
        // application lines it up and orders its calculation: a tall result beside its definition
        // stays after it. The page is the anchor's page too.
        let anchored =
            raw.kind == RawRegionKind::Eq && (raw.top_px..=raw.bottom_px).contains(&raw.align_y_px);
        let placed = pages.place(
            raw.left_px,
            if anchored { raw.align_y_px } else { raw.top_px },
        );

        let top = pages.place(raw.left_px, raw.top_px);
        boxes.push(SourceBox {
            id: Some(id.clone()),
            page: top.page,
            x: top.x,
            y: top.y,
            width: f64::from((raw.right_px - raw.left_px).max(0)) * PX_TO_PT,
            height: f64::from((raw.bottom_px - raw.top_px).max(0)) * PX_TO_PT,
        });

        match raw.kind {
            RawRegionKind::Text => {
                let (text, props) = match &texts[idx] {
                    Some(bin) => (bin.text.clone(), paragraph_props(chunk, bin, &styles)),
                    None => (String::new(), Vec::new()),
                };
                let mut embedded = (idx + 1..raw_regions.len())
                    .take_while(|&j| inline[j] == Some(idx))
                    .map(|j| {
                        (
                            raw_regions[j].region_id,
                            chunk_of(j).map(|c| convert_eq(c, &mark)),
                        )
                    });
                let mut math_runs = Vec::new();
                for _ in text.matches(EMBED) {
                    math_runs.push(match embedded.next() {
                        Some((_, Some(EqOutcome::Math(stmt)))) => Some(print_statement(&stmt)),
                        Some((region_id, outcome)) => {
                            let reason = match outcome {
                                Some(EqOutcome::Issue(_, reason)) => reason,
                                _ => "not a math expression".to_owned(),
                            };
                            report.issue(
                                "math-unsupported",
                                Some(&id),
                                format!("inline math r{region_id} was not imported ({reason})"),
                            );
                            None
                        }
                        None => None,
                    });
                }
                // A text drawn on one line (one paragraph, less than two lines of Normal text
                // high) keeps no width of its own: our fonts are a little wider, and the width that
                // held it would wrap it, even inside a word.
                let one_line = texts[idx]
                    .as_ref()
                    .is_some_and(|t| t.paragraph_starts.len() <= 1)
                    && f64::from(raw.bottom_px - raw.top_px) * PX_TO_PT < 20.0;
                let width_pt = if raw.right_px > raw.left_px && !one_line {
                    let w = round2(((raw.right_px - raw.left_px) as f64) * PX_TO_PT);
                    (24.0..=600.0).contains(&w).then_some(w)
                } else {
                    None
                };
                let mut math_runs = math_runs.into_iter();
                let formats = texts[idx]
                    .as_ref()
                    .map(|t| t.formats.clone())
                    .unwrap_or_default();
                let mut paragraphs: Vec<Paragraph> = Vec::new();
                let mut runs: Vec<Run> = Vec::new();
                let mut piece = String::new();
                let mut piece_fmt = CharFmt::default();
                let flush = |runs: &mut Vec<Run>, piece: &mut String, fmt: CharFmt| {
                    if !piece.is_empty() {
                        runs.push(Run::Text(TextRun {
                            text: std::mem::take(piece),
                            bold: fmt.bold,
                            size: fmt.size.map(f64::from),
                            ..TextRun::default()
                        }));
                    }
                };
                for (k, c) in text.chars().enumerate() {
                    let fmt = formats.get(k).copied().unwrap_or_default();
                    match c {
                        '\n' => {
                            flush(&mut runs, &mut piece, piece_fmt);
                            let (style, align) =
                                props.get(paragraphs.len()).copied().unwrap_or_default();
                            paragraphs.push(Paragraph {
                                style,
                                align,
                                runs: std::mem::take(&mut runs),
                            });
                        }
                        EMBED => {
                            flush(&mut runs, &mut piece, piece_fmt);
                            if let Some(Some(math)) = math_runs.next() {
                                runs.push(Run::Math(MathRun {
                                    text: math,
                                    ..MathRun::default()
                                }));
                            }
                        }
                        _ => {
                            let fmt = CharFmt {
                                symbol: false,
                                ..fmt
                            };
                            if fmt != piece_fmt {
                                flush(&mut runs, &mut piece, piece_fmt);
                                piece_fmt = fmt;
                            }
                            piece.push(c);
                        }
                    }
                }
                flush(&mut runs, &mut piece, piece_fmt);
                let (style, align) = props.get(paragraphs.len()).copied().unwrap_or_default();
                paragraphs.push(Paragraph { style, align, runs });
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
            RawRegionKind::Eq => match convert_eq(chunk, &mark) {
                EqOutcome::Plot(plot) => {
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
                }
                EqOutcome::Math(statement) => {
                    regions.push(DocumentRegion::Math(Box::new(Region {
                        id,
                        page: placed.page,
                        x: placed.x,
                        y: placed.y,
                        enabled: true,
                        statement: Arc::new(statement),
                    })));
                    report.regions_imported += 1;
                }
                EqOutcome::Issue(code, message) => report.issue(code, Some(&id), message),
            },
            RawRegionKind::PageBreak => {}
            RawRegionKind::Picture => match metafile_image(chunk) {
                Ok(resource) => {
                    let key = super::picture::store(&mut resources, resource);
                    // The picture's box, as the reference application drew it.
                    let size = [
                        round2(((raw.right_px - raw.left_px).max(1) as f64) * PX_TO_PT),
                        round2(((raw.bottom_px - raw.top_px).max(1) as f64) * PX_TO_PT),
                    ];
                    regions.push(DocumentRegion::Image(crate::image::ImageRegion {
                        id,
                        page: placed.page,
                        x: placed.x,
                        y: placed.y,
                        enabled: true,
                        resource: key,
                        size,
                    }));
                    report.regions_imported += 1;
                }
                Err(reason) => report.issue(
                    "picture-not-imported",
                    Some(&id),
                    format!("picture (a Windows metafile) was not imported: {reason}"),
                ),
            },
        }
    }

    widen_texts(&mut regions, &boxes, &page);
    super::implicit::complete(&mut regions, &mut report);
    super::syms::free_symbolic_names(&mut regions, false, &mut report);
    super::redefine::rename_redefined_functions(&mut regions, &mut report);

    let document = ProjectDocument {
        id: DocumentId::new("Imported.eqv").expect("a plain file name is a valid id"),
        content_hash: "import".into(),
        settings: CalculationSettings::default(),
        environment: None,
        page,
        result_formats: Default::default(),
        numeric_options: Default::default(),
        math_breaks: Default::default(),
        resources,
        assets: Default::default(),
        page_breaks: pages.breaks,
        regions: regions.into_iter().map(Arc::new).collect(),
    };

    let text = write_document(&document).map_err(|e| ImportError::Write(e.to_string()))?;
    let text = crate::worksheet_file::rebind_plain_names(&text).map_err(ImportError::Write)?;
    Ok(Imported { text, report })
}

/// The text of an expression, with the parentheses its grouping needs.
fn print_expr_region(expr: Expr) -> String {
    let mut stmt = Statement::synth(StatementKind::ExprRegion { expr });
    crate::syntax::normalize_statement(&mut stmt);
    print_statement(&stmt)
}

/// The document's text styles by object id: their records follow the class definition `TextStyle`
/// up to `font_style_list`, with consecutive ids, each ending with the style's name.
fn text_styles(data: &[u8]) -> HashMap<usize, String> {
    let mut styles = HashMap::new();
    let Some(start) = find_bytes(data, b"\x09TextStyle", 0) else {
        return styles;
    };
    let Some(end) = find_bytes(data, b"font_style_list", start) else {
        return styles;
    };
    // The records after the first one start with `<id> 3e 02 40`.
    let markers: Vec<(usize, usize)> = (start..end.saturating_sub(4))
        .filter(|&p| data[p + 1..p + 4] == [0x3e, 0x02, 0x40] && data[p] >= 2)
        .map(|p| (p, data[p] as usize))
        .collect();
    let Some(&(_, first_marked)) = markers.first() else {
        return styles;
    };
    let mut bounds = vec![(start, first_marked - 1)];
    bounds.extend(markers.iter().copied());
    for (k, &(from, id)) in bounds.iter().enumerate() {
        let to = bounds.get(k + 1).map(|&(p, _)| p).unwrap_or(end);
        if let Some(name) = last_name(&data[from..to]) {
            styles.insert(id, name);
        }
    }
    styles
}

/// The last length-prefixed name (printable ASCII) in `bytes`.
fn last_name(bytes: &[u8]) -> Option<String> {
    (0..bytes.len()).rev().find_map(|i| {
        let len = bytes[i] as usize;
        let name = bytes.get(i + 1..i + 1 + len)?;
        let printable = (3..=40).contains(&len)
            && name[0].is_ascii_uppercase()
            && name.iter().all(|&b| (0x20..0x7f).contains(&b))
            && bytes.get(i + 1 + len) == Some(&0);
        printable.then(|| String::from_utf8_lossy(name).into_owned())
    })
}

/// The paragraph style and alignment of each paragraph of a text, from the paragraph properties that
/// follow its characters: `<mask> <fields> <u32 0> 03 <style id>`, the fields whose bit is set in
/// `mask` being left out of six, field 4 being the alignment. Empty when they are not read.
fn paragraph_props(
    chunk: &[u8],
    text: &BinText,
    styles: &HashMap<usize, String>,
) -> Vec<(ParagraphStyle, ParagraphAlign)> {
    if styles.is_empty() {
        return Vec::new();
    }
    let window_end = chunk.len().min(text.end + 2048);
    // (first character, style, alignment) of each range, in order.
    let mut ranges: Vec<(usize, ParagraphStyle, ParagraphAlign)> = Vec::new();
    let mut first = 0;
    let mut p = text.end;
    while p < window_end && first < text.len {
        let Some((style_id, align, after, run)) = par_prop_at(chunk, p, text.len, styles) else {
            p += 1;
            continue;
        };
        let style = match styles[&style_id].as_str() {
            "Heading 1" => ParagraphStyle::Heading1,
            "Heading 2" => ParagraphStyle::Heading2,
            "Heading 3" => ParagraphStyle::Heading3,
            "Title" => ParagraphStyle::Title,
            "Subtitle" => ParagraphStyle::Subtitle,
            _ => ParagraphStyle::Normal,
        };
        let align = if align == Some(2) {
            ParagraphAlign::Center
        } else {
            ParagraphAlign::Left
        };
        ranges.push((first, style, align));
        first += run.unwrap_or(text.len);
        p = after;
    }
    text.paragraph_starts
        .iter()
        .map(|&start| {
            ranges
                .iter()
                .rev()
                .find(|(from, _, _)| *from <= start)
                .map(|&(_, style, align)| (style, align))
                .unwrap_or_default()
        })
        .collect()
}

/// The paragraph properties starting at `p`, when the bytes there have their form: the style id, the
/// alignment field, where they end, and the length of their range (the `3c <u32>` before them).
fn par_prop_at(
    chunk: &[u8],
    p: usize,
    text_len: usize,
    styles: &HashMap<usize, String>,
) -> Option<(usize, Option<u32>, usize, Option<usize>)> {
    let mask = *chunk.get(p)?;
    if mask & 0xc0 != 0 {
        return None;
    }
    let present: Vec<usize> = (0..6).filter(|bit| mask & (1 << bit) == 0).collect();
    let mut align = None;
    let mut q = p + 1;
    for &field in &present {
        let value = read_u32_le(chunk, q)?;
        if value != u32::MAX && value > 0xffff {
            return None;
        }
        if field == 4 && value != u32::MAX {
            align = Some(value);
        }
        q += 4;
    }
    if read_u32_le(chunk, q)? != 0 || *chunk.get(q + 4)? != 0x03 {
        return None;
    }
    let (style_id, after) = decode_varint(chunk, q + 5)?;
    if !styles.contains_key(&style_id) {
        return None;
    }
    // The range record `3c <u32 length>` a few bytes before (its class defined in place in the
    // first text of a file, which puts the length 3 bytes later).
    let run = (p.saturating_sub(24)..p).rev().find_map(|r| {
        (chunk[r] == 0x3c).then_some(())?;
        [r + 1, r + 4]
            .into_iter()
            .filter_map(|o| read_u32_le(chunk, o))
            .map(|v| v as usize)
            .find(|v| (1..=text_len).contains(v))
    });
    Some((style_id, align, after, run))
}

/// The image of a picture region: its Windows metafile (`mcad_metafile`, a standard WMF that starts
/// `01 00 09 00 00 03`, its size in 16-bit words at offset 6) converted to SVG.
pub(super) fn metafile_image(chunk: &[u8]) -> Result<crate::image::ImageResource, String> {
    let start = find_bytes(chunk, &[0x01, 0x00, 0x09, 0x00, 0x00, 0x03], 0)
        .ok_or("no Windows metafile in the picture")?;
    let words = read_u32_le(chunk, start + 6).ok_or("truncated metafile header")? as usize;
    let mut wmf = chunk
        .get(start..start + words * 2)
        .ok_or("truncated metafile")?
        .to_vec();
    default_font_precision(&mut wmf);
    let wmf = wmf.as_slice();
    let svg = wmf_core::converter::convert_to_svg(wmf).map_err(|e| e.to_string())?;
    let svg = match metafile_window(wmf) {
        Some(window) => with_view_box(&String::from_utf8_lossy(&svg), window).into_bytes(),
        None => svg,
    };
    crate::image::resource_from_bytes(&svg)
        .map(|(resource, _)| resource)
        .map_err(|e| e.to_string())
}

/// Sets the output precision of the fonts to the default where it is 2, a value that asks nothing
/// of the font and that the converter refuses.
fn default_font_precision(wmf: &mut [u8]) {
    const CREATE_FONT: [u8; 2] = [0xFB, 0x02];
    let mut p = 18;
    while let Some(words) = read_u32_le(wmf, p).filter(|words| *words >= 3) {
        if wmf.get(p + 4..p + 6) == Some(&CREATE_FONT[..]) {
            // After the size and the function: five 16-bit values, then italic, underline, strike
            // out and character set, one byte each.
            if let Some(precision) = wmf.get_mut(p + 20).filter(|value| **value == 2) {
                *precision = 0;
            }
        }
        p += words as usize * 2;
    }
}

/// The size of the logical window of a metafile when its drawing starts: the last `SetWindowExt`
/// record (y before x) before the first record that draws. Its origin is not needed: the converter
/// measures from it.
fn metafile_window(wmf: &[u8]) -> Option<(i16, i16)> {
    const DRAWING: [u16; 20] = [
        0x0213, 0x0324, 0x0325, 0x041B, 0x0418, 0x061C, 0x0817, 0x081A, 0x0830, 0x0538, 0x0521,
        0x0A32, 0x0B41, 0x0F43, 0x0940, 0x041F, 0x0922, 0x0B23, 0x0228, 0x0419,
    ];
    let word =
        |at: usize| -> Option<i16> { Some(i16::from_le_bytes([*wmf.get(at)?, *wmf.get(at + 1)?])) };
    let mut extent = None;
    let mut p = 18;
    while let Some(size) = read_u32_le(wmf, p) {
        let size = size as usize * 2;
        let function = u16::from_le_bytes([*wmf.get(p + 4)?, *wmf.get(p + 5)?]);
        if size < 6 || function == 0 || DRAWING.contains(&function) {
            break;
        }
        if function == 0x020C {
            extent = Some((word(p + 8)?, word(p + 6)?));
        }
        p += size;
    }
    extent.filter(|&(w, h)| w > 0 && h > 0)
}

/// `svg` with the view box of its root element set to a window of that size.
fn with_view_box(svg: &str, (width, height): (i16, i16)) -> String {
    let value = format!("0 0 {width} {height}");
    let Some(root) = svg.find("<svg") else {
        return svg.to_owned();
    };
    let tag_end = svg[root..].find('>').map(|e| root + e).unwrap_or(svg.len());
    match svg[root..tag_end].find("viewBox=\"") {
        Some(at) => {
            let start = root + at + "viewBox=\"".len();
            let end = svg[start..].find('"').map(|e| start + e).unwrap_or(start);
            format!("{}{}{}", &svg[..start], value, &svg[end..])
        }
        None => format!(
            "{} viewBox=\"{}\"{}",
            &svg[..root + 4],
            value,
            &svg[root + 4..]
        ),
    }
}

/// What a math region converts to.
enum EqOutcome {
    Plot(PlotSpec),
    Math(Statement),
    /// Not imported: the report code and message.
    Issue(&'static str, String),
}

/// Converts the body of an `eqRegion`.
/// `mark` is the reference to the class of the tree records (see [`tree_mark`]).
fn convert_eq(chunk: &[u8], mark: &[u8]) -> EqOutcome {
    if find_tree_root(chunk, mark).is_none() {
        // Embedded 2D/3D plots or components with no expression tree.
        return if find_bytes(chunk, b"d2_graph_format", 0).is_some()
            || find_bytes(chunk, &[0x40, 0x40, 0x19, 0xc1], 0).is_some()
        {
            EqOutcome::Issue(
                "plot-not-imported",
                "plot region in binary .mcd was not imported".into(),
            )
        } else {
            EqOutcome::Issue(
                "math-unsupported",
                "equation region has no expression tree".into(),
            )
        };
    }
    let tree = match parse_binary_tree(chunk, mark) {
        Ok(tree) => tree,
        Err(reason) => {
            return EqOutcome::Issue(
                "math-unsupported",
                format!("math expression was not imported ({reason})"),
            )
        }
    };
    if top_node(&tree).is_some_and(|top| tree.nodes[top].kind == KIND_COMPONENT) {
        return EqOutcome::Issue(
            "component-not-imported",
            "components (spreadsheet, data and scripted components) are not imported".into(),
        );
    }
    if let Some(plot) = try_tree_to_xy_plot(&tree) {
        return EqOutcome::Plot(plot);
    }
    match tree_to_statement(&tree) {
        Ok(mut stmt) => {
            // The parentheses that two-dimensional groupings need in text.
            crate::syntax::normalize_statement(&mut stmt);
            match parse_statement(&print_statement(&stmt)) {
                Ok(validated) => EqOutcome::Math(validated),
                Err(err) => EqOutcome::Issue(
                    "math-unsupported",
                    format!("math expression could not be represented ({err})"),
                ),
            }
        }
        Err(reason) => EqOutcome::Issue(
            "math-unsupported",
            format!("math expression was not imported ({reason})"),
        ),
    }
}

/// For each region, the index of the text it is embedded in: the math regions stored right after
/// a text, inside its box, one for each embedded object of the text.
fn inline_math_regions(raw: &[RawRegion], texts: &[Option<BinText>]) -> Vec<Option<usize>> {
    let mut owner = vec![None; raw.len()];
    for (idx, text) in texts.iter().enumerate() {
        let Some(text) = text else { continue };
        let objects = text.text.matches(EMBED).count();
        let host = &raw[idx];
        // A little slack: an inline region may start a pixel or two before its text.
        let inside = |r: &RawRegion| {
            r.left_px >= host.left_px - 4
                && r.left_px <= host.right_px
                && r.top_px >= host.top_px - 4
                && r.top_px <= host.bottom_px
        };
        for j in (idx + 1..raw.len()).take(objects) {
            if raw[j].kind != RawRegionKind::Eq || !inside(&raw[j]) {
                break;
            }
            owner[j] = Some(idx);
        }
    }
    owner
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

/// The pages of the worksheet: it is one continuous canvas, cut where a page is full and at the
/// page breaks.
struct Pages {
    margins: Margins,
    height: f64,
    /// Where each run of pages starts on the canvas, points, and the number of its first page. A
    /// run starts at the top of the worksheet and at every page break.
    runs: Vec<(f64, u32)>,
    breaks: Vec<PageBreak>,
}

impl Pages {
    fn new(page: &PageSetup, mut break_tops: Vec<i32>) -> Pages {
        let mut pages = Pages {
            margins: page.margins,
            height: page.content_height().max(72.0),
            runs: vec![(0.0, 1)],
            breaks: Vec::new(),
        };
        break_tops.sort_unstable();
        break_tops.dedup();
        for top in break_tops.into_iter().filter(|top| *top > 0) {
            let end = pages.place(0, top);
            pages.breaks.push(PageBreak {
                page: end.page,
                y: end.y,
                auto: false,
            });
            pages.runs.push((f64::from(top) * PX_TO_PT, end.page + 1));
        }
        pages
    }

    fn place(&self, left_px: i32, top_px: i32) -> Placement {
        let y_pt = f64::from(top_px.max(0)) * PX_TO_PT;
        let run = self.runs.iter().rev().find(|(start, _)| *start <= y_pt);
        let (start, first) = *run.expect("the first run starts at the top of the worksheet");
        let full = ((y_pt - start) / self.height).floor();
        Placement {
            page: first + full as u32,
            x: round2(self.margins.left + f64::from(left_px.max(0)) * PX_TO_PT),
            y: round2(self.margins.top + (y_pt - start - full * self.height)),
        }
    }
}

/// The characters of a text region and where they are in its body.
struct BinText {
    text: String,
    /// Where the characters end in the body, and how many there are.
    end: usize,
    len: usize,
    /// The offset of each paragraph's first character among the characters.
    paragraph_starts: Vec<usize>,
    /// The format of each character of `text`.
    formats: Vec<CharFmt>,
}

/// The formatting a text writes on a character (MC-B9, MC-B12).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct CharFmt {
    symbol: bool,
    bold: bool,
    /// The size in points, when one other than the default is written.
    size: Option<u32>,
}

/// Extracts plain text from a `TextRegion` body's `CharacterMap`.
fn extract_binary_text(chunk: &[u8], char_map_id: Option<usize>) -> Option<BinText> {
    // First TextRegion has literal `RangeMap` + 10 bytes + length + text.
    if let Some(rm) = find_bytes(chunk, b"\x08RangeMap", 0) {
        let len_off = rm + 9 + 10;
        if let Some(text) = read_len_prefixed_text(chunk, len_off) {
            return Some(text);
        }
    }
    // Subsequent TextRegions have `0x01 <char_map_id_varint> <len> <text>`.
    if let Some(cm_id) = char_map_id {
        let mut pat = vec![0x01];
        pat.extend_from_slice(&encode_varint(cm_id));
        if let Some(pos) = find_bytes(chunk, &pat, 0) {
            let len_off = pos + pat.len();
            if let Some(text) = read_len_prefixed_text(chunk, len_off) {
                return Some(text);
            }
        }
    }
    None
}

fn read_len_prefixed_text(data: &[u8], off: usize) -> Option<BinText> {
    let first = *data.get(off)? as usize;
    let (len, start) = if first == 0xff {
        let lo = *data.get(off + 1)? as usize;
        let hi = *data.get(off + 2)? as usize;
        (lo | (hi << 8), off + 3)
    } else {
        // The length is a variable-length integer: two bytes from 64 characters on.
        decode_varint(data, off)?
    };
    let raw = data.get(start..start + len)?;
    let char_formats = char_formats(data, start + len, len);
    let mut out = String::with_capacity(len);
    let mut formats = Vec::with_capacity(len);
    for (k, &b) in raw.iter().enumerate() {
        let fmt = char_formats.get(k).copied().unwrap_or_default();
        let c = match b {
            b'\r' => '\n',
            b'\t' => '\t',
            // Where an object (an inline math region) is embedded.
            0x01 => EMBED,
            0x20..=0x7e | 0xa0..=0xff if fmt.symbol => symbol_char(b),
            0x20..=0x7e | 0xa0..=0xff => b as char,
            _ => continue,
        };
        out.push(c);
        formats.push(fmt);
    }
    let paragraph_starts = std::iter::once(0)
        .chain(
            raw.iter()
                .enumerate()
                .filter(|(_, &b)| b == b'\r')
                .map(|(k, _)| k + 1),
        )
        .collect();
    Some(BinText {
        text: out,
        end: start + len,
        len,
        paragraph_starts,
        formats,
    })
}

/// The format of each of the `len` characters of a text ending at `end`, from the map of character
/// runs that follows the text: run records `<id> 3c <u32 length>`, each followed by its properties
/// `<id + 1> 38 …`, the next run being `<id + 2> 3c …`. Empty when the map is not read.
fn char_formats(data: &[u8], end: usize, len: usize) -> Vec<CharFmt> {
    // The first run record: an id, `3c`, a length that fits, and the properties' id right after.
    let window = data.get(end..data.len().min(end + 64)).unwrap_or(&[]);
    let first = (0..window.len()).find_map(|i| {
        let (id, after) = decode_varint(window, i)?;
        let run = read_u32_le(window, after + 1)? as usize;
        let (props, props_end) = decode_varint(window, after + 5)?;
        (window.get(after) == Some(&0x3c)
            && (1..=len).contains(&run)
            && props == id + 1
            // `38` names the properties' class; the first map of a file defines it instead.
            && matches!(window.get(props_end), Some(&0x38) | Some(&0x00)))
        .then_some((end + i, id))
    });
    let Some((mut at, mut id)) = first else {
        return Vec::new();
    };
    let mut formats = Vec::with_capacity(len);
    while formats.len() < len {
        let Some((_, after)) = decode_varint(data, at) else {
            return Vec::new();
        };
        let Some(run) = read_u32_le(data, after + 1) else {
            return Vec::new();
        };
        let props_start = after + 5;
        // The next run record, or the end of the map: a run is never longer than 512 bytes of
        // properties.
        let mut next_pat = encode_varint(id + 2);
        next_pat.push(0x3c);
        let limit = data.len().min(props_start + 512);
        let next = find_bytes(&data[..limit], &next_pat, props_start);
        let fmt = char_props(&data[props_start..next.unwrap_or(limit)]);
        formats.extend(std::iter::repeat_n(
            fmt,
            (run as usize).min(len - formats.len()),
        ));
        match next {
            Some(pos) => {
                at = pos;
                id += 2;
            }
            None => break,
        }
    }
    if formats.len() == len {
        formats
    } else {
        Vec::new()
    }
}

/// The format of a character run's properties `<id> 38 <ref> <mask> <fields> <font name>`: six u32
/// fields of which those whose bit is set in `mask` are left out, field 0 the size in points and
/// field 1 bold. Only the Symbol font is told apart when the fields are not read.
fn char_props(props: &[u8]) -> CharFmt {
    let symbol = find_bytes(props, b"\x06Symbol", 0).is_some();
    let read = || -> Option<CharFmt> {
        let (_, after_id) = decode_varint(props, 0)?;
        let at = if props.get(after_id) == Some(&0x38) {
            after_id + 1
        } else {
            // The first properties of a file define their class in place.
            find_bytes(props, b"ChrPropData", after_id)? + 11 + 6 + 4
        };
        let (_, mut q) = decode_varint(props, at)?;
        let mask = *props.get(q)?;
        q += 1;
        let mut fields = [None; 6];
        for (bit, field) in fields.iter_mut().enumerate() {
            if mask & (1 << bit) == 0 {
                *field = Some(read_u32_le(props, q)?);
                q += 4;
            }
        }
        let name_len = *props.get(q)? as usize;
        let name = props.get(q + 1..q + 1 + name_len)?;
        Some(CharFmt {
            symbol: name == b"Symbol",
            bold: fields[1].is_some_and(|b| b != 0),
            size: fields[0].filter(|&pt| (1..=400).contains(&pt) && pt != DEFAULT_TEXT_PT),
        })
    };
    read().unwrap_or(CharFmt {
        symbol,
        ..CharFmt::default()
    })
}

/// The character a byte shows in the Symbol font: Greek letters and math signs.
pub(super) fn symbol_char(b: u8) -> char {
    const LOWER: &str = "αβχδεφγηιϕκλμνοπθρστυϖωξψζ";
    const UPPER: &str = "ΑΒΧΔΕΦΓΗΙϑΚΛΜΝΟΠΘΡΣΤΥςΩΞΨΖ";
    match b {
        b'a'..=b'z' => LOWER.chars().nth((b - b'a') as usize).unwrap_or(b as char),
        b'A'..=b'Z' => UPPER.chars().nth((b - b'A') as usize).unwrap_or(b as char),
        0xa5 => '∞',
        0xa3 => '≤',
        0xb3 => '≥',
        0xb9 => '≠',
        0xb1 => '±',
        0xb4 => '×',
        0xb8 => '÷',
        0xae => '→',
        0xac => '←',
        0xb6 => '∂',
        0xd6 => '√',
        0xbc => '…',
        _ => b as char,
    }
}

// ---- Binary expression tree parser -----------------------------------------------------------

/// Where the root record of a math region's tree is.
enum TreeRoot {
    /// A record with its id and class reference before it, starting at this offset.
    Prefixed(usize),
    /// The root that follows the class definition of `tree`: its record (from the kind on)
    /// starts at this offset.
    AfterClass(usize),
}

/// The reference to the class `tree` that follows the id of every record of an expression tree. Its
/// number depends on the version that wrote the file, and its definition in the file gives it.
fn tree_mark(data: &[u8]) -> Vec<u8> {
    encode_varint(find_class_id(data, b"tree").map_or(0x40, |(_, id)| id))
}

fn find_tree_root(chunk: &[u8], mark: &[u8]) -> Option<TreeRoot> {
    if let Some(rpos) = find_bytes(chunk, &[mark, &[0x0d, 0x70]].concat(), 0) {
        // Step back over the root node's varint id (1, 2, or 3 bytes).
        let start = if rpos >= 2 && chunk[rpos - 2] >= 0x80 {
            rpos - 3
        } else if rpos >= 2 && (0x40..0x80).contains(&chunk[rpos - 2]) {
            rpos - 2
        } else {
            rpos.checked_sub(1)?
        };
        return Some(TreeRoot::Prefixed(start));
    }
    // `tree`, 6 bytes, the 32-bit class id, then the root record without a prefix.
    let class = find_bytes(chunk, b"tree", 0)?;
    let root = class + 5 + 6 + 4;
    (chunk.get(root..root + 2) == Some(&[0x0d, 0x70])).then_some(TreeRoot::AfterClass(root))
}

fn parse_binary_tree(chunk: &[u8], mark: &[u8]) -> Result<BinTree, String> {
    let mut ids: Vec<usize> = Vec::new();
    let mut parents: Vec<usize> = Vec::new();
    let mut nodes: Vec<BinTreeNode> = Vec::new();
    let mut i = match find_tree_root(chunk, mark).ok_or("expression tree has no root")? {
        TreeRoot::Prefixed(start) => start,
        TreeRoot::AfterClass(root) => {
            // The record after the root names the root's id as its parent.
            let mut next = root + 7;
            let (child, parent) = loop {
                let (id, after_id) =
                    decode_varint(chunk, next).ok_or("truncated tree after its root")?;
                if chunk.get(after_id..after_id + mark.len()) == Some(mark) {
                    let (parent, _) = decode_varint(chunk, after_id + mark.len() + 5)
                        .ok_or("truncated tree record")?;
                    break (id, parent);
                }
                next += 1;
                if next > root + 16 {
                    return Err("expression tree has no record after its root".into());
                }
            };
            if parent + 1 != child {
                return Err("expression tree root has no id".into());
            }
            ids.push(parent);
            parents.push(0);
            nodes.push(BinTreeNode {
                kind: KIND_EQ_ROOT,
                rel: 0,
                text: None,
                matrix_hint: None,
                left: None,
                right: None,
            });
            next
        }
    };

    while let Some((id, after_id)) = decode_varint(chunk, i) {
        if chunk.get(after_id..after_id + mark.len()) != Some(mark) {
            break;
        }
        let k = after_id + mark.len();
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
            // The last leaf of a matrix cell is followed by `<u32 cols> <u8 rows> <u8 cols>`,
            // after one zero byte when the cell is not that leaf alone.
            matrix_hint = matrix_size_at(chunk, j).or_else(|| {
                (chunk.get(j) == Some(&0))
                    .then(|| matrix_size_at(chunk, j + 1))
                    .flatten()
            });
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
        next_pat.extend_from_slice(mark);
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

/// The `<u32 cols> <u8 rows> <u8 cols>` size of a matrix at `off`, when the two column counts agree.
fn matrix_size_at(chunk: &[u8], off: usize) -> Option<(usize, usize)> {
    let cols32 = read_u32_le(chunk, off)?;
    let rows = *chunk.get(off + 4)? as usize;
    let cols = *chunk.get(off + 5)? as usize;
    (rows >= 1 && cols >= 1 && cols32 == cols as u32).then_some((rows, cols))
}

// ---- Tree to Equavela AST --------------------------------------------------------------------

/// The node of the statement. `0x4013` and `0x4014` stand around a statement and change neither its
/// look nor its calculation.
fn top_node(tree: &BinTree) -> Option<usize> {
    let mut index = tree.root;
    loop {
        let node = &tree.nodes[index];
        index = node.right.or(node.left)?;
        if !matches!(tree.nodes[index].kind, 0x4013 | 0x4014) {
            return Some(index);
        }
    }
}

fn tree_to_statement(tree: &BinTree) -> Result<Statement, String> {
    let top = top_node(tree).ok_or("empty expression tree")?;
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
    // `0xc496` and `0xc216` wrap `(stored result, unit)`; the unit can be missing.
    let unit_idx = if matches!(n.kind, 0xc496 | 0xc216) {
        n.right
    } else {
        Some(idx)
    };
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
            // A name never starts with a digit: a number can carry the flag of a name.
            let number = text.starts_with(|c: char| c.is_ascii_digit() || c == '.');
            if node.rel & 0x3f == NAME_LEAF && !number {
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
        KIND_PARENS | 0x608e => {
            let inner = node_to_expr(tree, node.right.or(node.left))?;
            // A matrix is drawn between parentheses of its own: they are not a grouping.
            if matches!(inner.kind, ExprKind::Matrix { .. }) {
                Ok(inner)
            } else {
                Ok(Expr::synth(ExprKind::Paren {
                    expr: Box::new(inner),
                }))
            }
        }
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
            // The cells are stored in the reverse of column-major order.
            cell_ids.reverse();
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
            let mut body: Vec<Stmt> = Vec::with_capacity(line_ids.len());
            for l in line_ids {
                let e = node_to_expr(tree, Some(l))?;
                // `v otherwise` right after an `if` line is that line's `otherwise` branch.
                if tree.nodes[l].kind == KIND_OTHERWISE {
                    if let Some(Stmt {
                        kind:
                            StmtKind::If {
                                else_body: else_body @ None,
                                ..
                            },
                        ..
                    }) = body.last_mut()
                    {
                        *else_body = Some(expr_to_body(e));
                        continue;
                    }
                }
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
        // `otherwise` outside a program line that follows an `if`: its value.
        KIND_OTHERWISE => node_to_expr(tree, node.left.or(node.right)),
        // Unary / arithmetic / relational
        0x4b95 => Ok(Expr::synth(ExprKind::Neg {
            expr: Box::new(node_to_expr(tree, node.right.or(node.left))?),
        })),
        0xc789 => bin(BinaryOp::Add),
        0xc788 => bin(BinaryOp::Sub),
        // The addition that continues on the next line.
        0xc736 => {
            let left = node_to_expr(tree, node.left)?;
            let right = node_to_expr(tree, node.right)?;
            Ok(Expr::synth(ExprKind::binary(
                BinaryOp::Add,
                left,
                right,
                true,
            )))
        }
        // `0xca35` is a multiplication with a display style of its own.
        0xca06 | 0xca35 => bin(BinaryOp::Mul),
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
            // `a, b .. c` has a sequence on the left.
            let mut starts = Vec::new();
            if let Some(left) = node.left {
                collect_sequence(tree, left, &mut starts);
            }
            let [first, rest @ ..] = starts.as_slice() else {
                return Err("a range without a first value".into());
            };
            let second = match rest {
                [] => None,
                [second] => Some(Box::new(node_to_expr(tree, Some(*second))?)),
                _ => return Err("a range with more than two values before its last".into()),
            };
            Ok(Expr::synth(ExprKind::Range {
                first: Box::new(node_to_expr(tree, Some(*first))?),
                second,
                last: Box::new(node_to_expr(tree, node.right)?),
            }))
        }
        0xfd04 | 0xcd04 => {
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
        0xfd34 | 0xcd34 => Ok(Expr::synth(ExprKind::Column {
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
        // The sum of the elements of a vector.
        0x4bb7 => Ok(super::mcd::vector_sum(node_to_expr(
            tree,
            node.right.or(node.left),
        )?)),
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
                glyph: BoundGlyph::In,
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
        // Range product: left = var, right = body
        0xc921 => {
            let var = expr_to_ident(node_to_expr(tree, node.left)?);
            let body = node_to_expr(tree, node.right)?;
            Ok(Expr::synth(ExprKind::Prod {
                var,
                index: None,
                bounds: None,
                body: Box::new(body),
            }))
        }
        // Indefinite integral: left = var, right = body
        0xf943 | 0xc943 => {
            let var = expr_to_ident(node_to_expr(tree, node.left)?);
            let body = node_to_expr(tree, node.right)?;
            Ok(Expr::synth(ExprKind::Integral {
                var,
                bounds: None,
                domain: None,
                algorithm: None,
                body: Box::new(body),
            }))
        }
        // `break` in a program.
        0x0a4d => Ok(Expr::synth(ExprKind::Program {
            body: vec![Stmt::synth(StmtKind::Break)],
        })),
        KIND_SEQUENCE => Err("a list of expressions outside a call, an index or a range".into()),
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
                let src = print_expr_region(expr);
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
    let src = print_expr_region(expr);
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
    use super::find_bytes;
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

    /// A binary file with one text region holding `text` (its length written as the format's
    /// variable-length integer) and one math region holding the tree `records`.
    fn binary_mcd(text: &[u8], records: &[&[u8]]) -> Vec<u8> {
        binary_mcd_at(text, [24, 20, 520, 40], [24, 60, 100, 80], records)
    }

    /// `binary_mcd` with the boxes `[left, top, right, bottom]` of the text and the math region.
    fn binary_mcd_at(
        text: &[u8],
        text_box: [i32; 4],
        math_box: [i32; 4],
        records: &[&[u8]],
    ) -> Vec<u8> {
        let mut buf: Vec<u8> = Vec::new();
        buf.extend_from_slice(b".MCAD 308000000  ");
        buf.push(10);
        buf.extend_from_slice(b"TextRegion");
        buf.extend_from_slice(&[2, 0, 0, 0, 0, 0]);
        buf.extend_from_slice(&0x2au32.to_le_bytes());
        buf.push(6);
        buf.extend_from_slice(b"shpBox");
        buf.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
        buf.extend_from_slice(&0x55u32.to_le_bytes());
        let [l, t, r, b] = text_box;
        for v in [l, t, r, b, l, t + 16, 0, 3] {
            buf.extend_from_slice(&v.to_le_bytes());
        }
        buf.push(12);
        buf.extend_from_slice(b"CharacterMap");
        buf.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
        buf.extend_from_slice(&0x2du32.to_le_bytes());
        buf.push(8);
        buf.extend_from_slice(b"RangeMap");
        buf.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0x3b, 0, 0, 0]);
        if text.len() < 0x40 {
            buf.push(text.len() as u8);
        } else {
            buf.extend_from_slice(&[0x40 | (text.len() >> 8) as u8, (text.len() & 0xff) as u8]);
        }
        buf.extend_from_slice(text);
        buf.push(8);
        buf.extend_from_slice(b"eqRegion");
        buf.extend_from_slice(&[2, 0, 0, 0, 0, 0]);
        buf.extend_from_slice(&0x42u32.to_le_bytes());
        buf.extend_from_slice(&[0x01, 0x40, 0x55]);
        let [l, t, r, b] = math_box;
        for v in [l, t, r, b, l, t + 12, 0, 4] {
            buf.extend_from_slice(&v.to_le_bytes());
        }
        for record in records {
            buf.extend_from_slice(record);
        }
        buf
    }

    const ROOT: &[u8] = &[1, 0x40, 0x40, 0x0d, 0x70, 0, 0, 0x00, 0, 0];

    #[test]
    fn reads_a_text_longer_than_63_characters_whole() {
        let text = b"Thanks to the separation principle, the two Riccati equations can be solved one at a time";
        assert!(text.len() > 63);
        let records: [&[u8]; 4] = [
            ROOT,
            &[2, 0x40, 0x40, 0x0b, 0xc1, 0, 0, 0x80, 1],
            &[3, 0x40, 0x40, 0x02, 0x0f, 0, 0, 0x64, 2, 0, 0, 2, 1, b'x'],
            &[
                4, 0x40, 0x40, 0x02, 0x0f, 0, 0, 0xb4, 2, 0, 0, 2, 1, 1, b'2',
            ],
        ];
        let imported = import_mcd_bytes(&binary_mcd(text, &records), "long_text.mcd").unwrap();
        let whole = std::str::from_utf8(text).unwrap();
        assert!(
            imported.text.contains(&format!("text: {whole}")),
            "{}",
            imported.text
        );
    }

    #[test]
    fn reads_the_cells_of_a_matrix_in_their_stored_reverse_order() {
        // `[a; b]` between its own parentheses: the cells hang from an empty node and are stored
        // last first, `b` then `a`; each cell is followed by `<u32 cols> <rows> <cols>`.
        let records: [&[u8]; 7] = [
            ROOT,
            &[2, 0x40, 0x40, 0x8e, 0x70, 0, 0, 0x80, 1],
            &[3, 0x40, 0x40, 0x30, 0xc1, 0, 0, 0x81, 2],
            &[4, 0x40, 0x40, 0x30, 0xc1, 0, 0, 0x41, 3],
            &[5, 0x40, 0x40, 0x00, 0x0f, 0, 0, 0x40, 4, 0, 0],
            &[
                6, 0x40, 0x40, 0x02, 0x0f, 0, 0, 0xa4, 4, 0, 0, 2, 1, b'b', 1, 0, 0, 0, 2, 1,
            ],
            &[
                7, 0x40, 0x40, 0x02, 0x0f, 0, 0, 0xa4, 3, 0, 0, 2, 1, b'a', 1, 0, 0, 0, 2, 1,
            ],
        ];
        let imported = import_mcd_bytes(&binary_mcd(b"Matrix", &records), "matrix.mcd").unwrap();
        assert!(
            imported.text.contains("math: \"[a; b]\""),
            "{}",
            imported.text
        );
    }

    #[test]
    fn reads_the_size_of_a_row_whose_cells_are_expressions() {
        // `[aᵀ, bᵀ]`: a cell that is not a single leaf has one zero byte before its size.
        let records: [&[u8]; 9] = [
            ROOT,
            &[2, 0x40, 0x40, 0x8e, 0x70, 0, 0, 0x80, 1],
            &[3, 0x40, 0x40, 0x30, 0xc1, 0, 0, 0x81, 2],
            &[4, 0x40, 0x40, 0x30, 0xc1, 0, 0, 0x41, 3],
            &[5, 0x40, 0x40, 0x00, 0x0f, 0, 0, 0x40, 4, 0, 0],
            &[6, 0x40, 0x40, 0xb3, 0x8c, 0, 0, 0x80, 4],
            &[
                7, 0x40, 0x40, 0x02, 0x0f, 0, 0, 0x64, 6, 0, 0, 2, 1, b'b', 0, 2, 0, 0, 0, 1, 2,
            ],
            &[8, 0x40, 0x40, 0xb3, 0x8c, 0, 0, 0x80, 3],
            &[
                9, 0x40, 0x40, 0x02, 0x0f, 0, 0, 0x64, 8, 0, 0, 2, 1, b'a', 0, 2, 0, 0, 0, 1, 2,
            ],
        ];
        let imported = import_mcd_bytes(&binary_mcd(b"Row", &records), "row.mcd").unwrap();
        assert!(
            imported.text.contains("math: \"[aᵀ, bᵀ]\""),
            "{}",
            imported.text
        );
    }

    /// The math text of the one math region of a file holding `records`.
    fn imported_math(records: &[&[u8]]) -> String {
        let imported = import_mcd_bytes(&binary_mcd(b"Region", records), "math.mcd").unwrap();
        let start = imported.text.find("math: ").expect("a math region") + 6;
        imported.text[start..].trim_end().to_owned()
    }

    /// A text one line high keeps no width of its own, so a wider font never wraps it inside a word.
    #[test]
    fn a_one_line_text_keeps_no_width() {
        let one_line = binary_mcd_at(b"Controllore", [24, 20, 90, 40], [24, 60, 100, 80], &[ROOT]);
        let imported = import_mcd_bytes(&one_line, "line.mcd").unwrap();
        assert!(!imported.text.contains("width:"), "{}", imported.text);
        let two_lines = binary_mcd_at(
            b"Controllore",
            [24, 20, 90, 60],
            [24, 80, 100, 100],
            &[ROOT],
        );
        let imported = import_mcd_bytes(&two_lines, "lines.mcd").unwrap();
        assert!(imported.text.contains("width: 53.46"), "{}", imported.text);
    }

    /// A text grows by the width our font needs over the one of the file, as far as the region
    /// beside it on the same lines allows.
    #[test]
    fn a_text_grows_into_the_free_room_to_its_right() {
        let room = |math_left: i32| {
            let file = binary_mcd_at(
                b"Controllore",
                [24, 20, 90, 60],
                [math_left, 30, math_left + 60, 50],
                &[ROOT],
            );
            let text = import_mcd_bytes(&file, "beside.mcd").unwrap().text;
            let start = text.find("width: ").expect("a width") + 7;
            text[start..].lines().next().unwrap().to_owned()
        };
        assert_eq!(room(200), "53.46");
        assert_eq!(room(94), "50.5");
        assert_eq!(room(92), "49.5");
    }

    /// A math region stands at the anchor of its first line, not at the top of its box: a tall
    /// result beside its definition then stays after the definition.
    #[test]
    fn places_a_math_region_at_the_anchor_of_its_first_line() {
        let records: [&[u8]; 8] = [
            ROOT,
            &[2, 0x40, 0x40, 0x8e, 0x70, 0, 0, 0x80, 1],
            &[3, 0x40, 0x40, 0x30, 0xc1, 0, 0, 0x81, 2],
            &[4, 0x40, 0x40, 0x30, 0xc1, 0, 0, 0x41, 3],
            &[5, 0x40, 0x40, 0x00, 0x0f, 0, 0, 0x40, 4, 0, 0],
            &[
                6, 0x40, 0x40, 0x02, 0x0f, 0, 0, 0xa4, 4, 0, 0, 2, 1, b'0', 1, 0, 0, 0, 2, 1,
            ],
            &[
                7, 0x40, 0x40, 0x02, 0x0f, 0, 0, 0xa4, 3, 0, 0, 2, 1, b'5', 1, 0, 0, 0, 2, 1,
            ],
            &[],
        ];
        // The box starts at 60 px and its first line at 72 px (54 pt).
        let file = binary_mcd_at(b"Region", [24, 20, 520, 40], [24, 60, 100, 120], &records);
        let imported = import_mcd_bytes(&file, "anchor.mcd").unwrap();
        let math = imported.text.find("math: ").unwrap();
        let place = &imported.text[..math];
        let at = place.rfind("at: ").unwrap();
        let y: f64 = place[at..]
            .split(['[', ',', ']'])
            .nth(2)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let top = imported_top_margin(&imported.text);
        assert!(
            (y - (top + 72.0 * super::PX_TO_PT)).abs() < 0.01,
            "{}",
            imported.text
        );
    }

    fn imported_top_margin(text: &str) -> f64 {
        let start = text.find("top: ").map(|i| i + 5).unwrap_or(0);
        text[start..]
            .split([',', '}'])
            .next()
            .and_then(|n| n.trim().parse().ok())
            .unwrap_or(72.0)
    }

    #[test]
    fn reads_a_number_with_the_flag_of_a_name_as_a_number() {
        // `[5; 0]` whose cells carry the flags of names.
        let math = imported_math(&[
            ROOT,
            &[2, 0x40, 0x40, 0x8e, 0x70, 0, 0, 0x80, 1],
            &[3, 0x40, 0x40, 0x30, 0xc1, 0, 0, 0x81, 2],
            &[4, 0x40, 0x40, 0x30, 0xc1, 0, 0, 0x41, 3],
            &[5, 0x40, 0x40, 0x00, 0x0f, 0, 0, 0x40, 4, 0, 0],
            &[
                6, 0x40, 0x40, 0x02, 0x0f, 0, 0, 0xa4, 4, 0, 0, 2, 1, b'0', 1, 0, 0, 0, 2, 1,
            ],
            &[
                7, 0x40, 0x40, 0x02, 0x0f, 0, 0, 0xa4, 3, 0, 0, 2, 1, b'5', 1, 0, 0, 0, 2, 1,
            ],
        ]);
        assert_eq!(math, "\"[5; 0]\"");
    }

    #[test]
    fn reads_the_addition_with_a_line_break_as_an_addition() {
        let math = imported_math(&[
            ROOT,
            &[2, 0x40, 0x40, 0x36, 0xc7, 0, 0, 0x80, 1],
            &[3, 0x40, 0x40, 0x02, 0x0f, 0, 0, 0x64, 2, 0, 0, 2, 1, b'a'],
            &[4, 0x40, 0x40, 0x02, 0x0f, 0, 0, 0xe4, 2, 0, 0, 2, 1, b'b'],
        ]);
        assert!(math.contains('+') && !math.contains('-'), "{math}");
    }

    #[test]
    fn reads_a_range_with_a_second_value() {
        // `x := 0, 1 .. 5`.
        let math = imported_math(&[
            ROOT,
            &[2, 0x40, 0x40, 0x0b, 0xc1, 0, 0, 0x80, 1],
            &[3, 0x40, 0x40, 0x02, 0x0f, 0, 0, 0x64, 2, 0, 0, 2, 1, b'x'],
            &[4, 0x40, 0x40, 0x17, 0xc2, 0, 0, 0x80, 2],
            &[5, 0x40, 0x40, 0x0a, 0xc3, 0, 0, 0x40, 4],
            &[
                6, 0x40, 0x40, 0x02, 0x0f, 0, 0, 0x74, 5, 0, 0, 2, 1, 1, b'0',
            ],
            &[
                7, 0x40, 0x40, 0x02, 0x0f, 0, 0, 0xb4, 5, 0, 0, 2, 1, 1, b'1',
            ],
            &[
                8, 0x40, 0x40, 0x02, 0x0f, 0, 0, 0xb4, 4, 0, 0, 2, 1, 1, b'5',
            ],
        ]);
        assert_eq!(math, "\"x := 0, 1..5\"");
    }

    #[test]
    fn reads_the_operators_that_stand_around_or_beside_a_name() {
        // A statement mark around the sum of a vector: `\u{2211} v =` with a stored result.
        let math = imported_math(&[
            ROOT,
            &[2, 0x40, 0x40, 0x14, 0x40, 0, 0, 0x80, 1],
            &[3, 0x40, 0x40, 0x13, 0x40, 0, 0, 0x80, 2],
            &[4, 0x40, 0x40, 0x8c, 0xc1, 0, 0, 0x80, 3],
            &[5, 0x40, 0x40, 0xb7, 0x4b, 0, 0, 0x40, 4],
            &[6, 0x40, 0x40, 0x02, 0x0f, 0, 0, 0xe4, 5, 0, 0, 2, 1, b'v'],
            &[7, 0x40, 0x40, 0x16, 0xc2, 0, 0, 0x80, 4],
            &[8, 0x40, 0x40, 0x00, 0x0f, 0, 0, 0x40, 7],
        ]);
        assert_eq!(math, "\"vsum(v) =\"");
        for (code, text) in [
            ([0x35, 0xca], "a·b"),
            ([0x21, 0xc9], "∏[a] b"),
            ([0x04, 0xcd], "a[b]"),
            ([0x34, 0xcd], "a⟨b⟩"),
            ([0x43, 0xf9], "∫[a] b"),
        ] {
            let math = imported_math(&[
                ROOT,
                &[2, 0x40, 0x40, code[0], code[1], 0, 0, 0x80, 1],
                &[3, 0x40, 0x40, 0x02, 0x0f, 0, 0, 0x64, 2, 0, 0, 2, 1, b'a'],
                &[4, 0x40, 0x40, 0x02, 0x0f, 0, 0, 0xe4, 2, 0, 0, 2, 1, b'b'],
            ]);
            assert_eq!(math, format!("\"{text}\""));
        }
    }

    #[test]
    fn a_page_break_ends_the_page_and_the_regions_below_start_the_next() {
        let class = |file: &mut Vec<u8>, name: &[u8], id: u32| {
            file.push(name.len() as u8);
            file.extend_from_slice(name);
            file.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
            file.extend_from_slice(&id.to_le_bytes());
        };
        let region_box = |file: &mut Vec<u8>, top: i32, id: i32| {
            file.extend_from_slice(&[0x01, 0x40, 0x55]);
            for v in [0, top, 8000, top + 10, 0, top, 0, id] {
                file.extend_from_slice(&v.to_le_bytes());
            }
        };
        let plain = import_mcd_bytes(&binary_mcd(b"Region", &[ROOT]), "plain.mcd").unwrap();
        assert!(!plain.text.contains("page-breaks"), "{}", plain.text);

        // The math region stands at 60 px, the first break at 40 px; the second one is far below.
        let records: [&[u8]; 4] = [
            ROOT,
            &[2, 0x40, 0x40, 0x0b, 0xc1, 0, 0, 0x80, 1],
            &[3, 0x40, 0x40, 0x02, 0x0f, 0, 0, 0x64, 2, 0, 0, 2, 1, b'x'],
            &[
                4, 0x40, 0x40, 0x02, 0x0f, 0, 0, 0xb4, 2, 0, 0, 2, 1, 1, b'2',
            ],
        ];
        let mut file = binary_mcd(b"Region", &records);
        class(&mut file, b"PageBreak", 0x45);
        region_box(&mut file, 40, 7);
        file.extend_from_slice(&[0x40, 0x45]);
        region_box(&mut file, 5000, 8);
        let imported = import_mcd_bytes(&file, "break.mcd").unwrap();
        assert_eq!(imported.report.page_breaks, 2);
        assert_eq!(imported.report.regions_total, 2);
        let id = super::DocumentId::new("break.eqv").unwrap();
        let parsed = crate::worksheet_file::parse_document(id, &imported.text).unwrap();
        let document = parsed.document;
        let margins = document.page.margins;
        let breaks = &document.page_breaks;
        assert_eq!((breaks[0].page, breaks[0].y), (1, margins.top + 30.0));
        // 4960 px below the first break: whole pages first, then the rest on the last one.
        let below = 4960.0 * super::PX_TO_PT;
        let full = (below / document.page.content_height()).floor();
        assert_eq!(breaks[1].page, 2 + full as u32);
        let pages: Vec<u32> = document.regions.iter().map(|r| r.page()).collect();
        assert_eq!(pages, [1, 2]);
    }

    #[test]
    fn reports_a_component_as_a_component() {
        let file = binary_mcd(
            b"Region",
            &[
                ROOT,
                &[2, 0x40, 0x40, 0x5e, 0xf1, 0, 0, 0x80, 1],
                &[3, 0x40, 0x40, 0x00, 0x0f, 0, 0, 0x40, 2],
            ],
        );
        let imported = import_mcd_bytes(&file, "component.mcd").unwrap();
        assert_eq!(imported.report.issues[0].code, "component-not-imported");
    }

    #[test]
    fn makes_an_otherwise_line_the_otherwise_branch_of_the_if_before_it() {
        // `f := program: 1 if x > 0; 0 otherwise`.
        let math = imported_math(&[
            ROOT,
            &[2, 0x40, 0x40, 0x0b, 0xc1, 0, 0, 0x80, 1],
            &[3, 0x40, 0x40, 0x02, 0x0f, 0, 0, 0x64, 2, 0, 0, 2, 1, b'f'],
            &[4, 0x40, 0x40, 0xc7, 0xf2, 0, 0, 0x80, 2],
            &[5, 0x40, 0x40, 0x49, 0xfe, 0, 0, 0x40, 4],
            &[
                6, 0x40, 0x40, 0x02, 0x0f, 0, 0, 0x74, 5, 0, 0, 2, 1, 1, b'1',
            ],
            &[7, 0x40, 0x40, 0x2e, 0xc5, 0, 0, 0x80, 5],
            &[8, 0x40, 0x40, 0x02, 0x0f, 0, 0, 0x64, 7, 0, 0, 2, 1, b'x'],
            &[
                9, 0x40, 0x40, 0x02, 0x0f, 0, 0, 0xb4, 7, 0, 0, 2, 1, 1, b'0',
            ],
            &[10, 0x40, 0x40, 0xce, 0x7d, 0, 0, 0x80, 4],
            &[
                11, 0x40, 0x40, 0x02, 0x0f, 0, 0, 0xb4, 10, 0, 0, 2, 1, 1, b'0',
            ],
        ]);
        let lines: Vec<&str> = math.lines().skip(1).map(str::trim).collect();
        assert_eq!(
            lines,
            ["f := program", "if x ≤ 0", "1", "else", "0"],
            "{math}"
        );
    }

    #[test]
    fn adds_the_parentheses_a_transposed_fraction_needs() {
        // `(a/b)ᵀ`, drawn by the reference application as `aᵀ` over `b`.
        let math = imported_math(&[
            ROOT,
            &[2, 0x40, 0x40, 0xb3, 0x8c, 0, 0, 0x80, 1],
            &[3, 0x40, 0x40, 0x07, 0xfb, 0, 0, 0x40, 2],
            &[4, 0x40, 0x40, 0x02, 0x0f, 0, 0, 0x64, 3, 0, 0, 2, 1, b'a'],
            &[5, 0x40, 0x40, 0x02, 0x0f, 0, 0, 0xe4, 3, 0, 0, 2, 1, b'b'],
        ]);
        assert_eq!(math, "\"(a/b)ᵀ\"");
    }

    #[test]
    fn reads_the_root_that_follows_the_class_definition_of_the_tree() {
        // The first math region of a file: the root record has no `<id> 40 40` prefix.
        let mut root = vec![4];
        root.extend_from_slice(b"tree");
        root.extend_from_slice(&[9, 0, 0, 0, 0, 0]);
        root.extend_from_slice(&0x40u32.to_le_bytes());
        root.extend_from_slice(&[0x0d, 0x70, 0, 0, 0x00, 0, 0]);
        let math = imported_math(&[
            &root,
            &[0x26, 0x40, 0x40, 0x0b, 0xc1, 0, 0, 0x80, 0x25],
            &[
                0x27, 0x40, 0x40, 0x02, 0x0f, 0, 0, 0x64, 0x26, 0, 0, 2, 1, b'x',
            ],
            &[
                0x28, 0x40, 0x40, 0x02, 0x0f, 0, 0, 0xb4, 0x26, 0, 0, 2, 1, 1, b'2',
            ],
        ]);
        assert_eq!(math, "\"x := 2\"");
    }

    #[test]
    fn reads_the_trees_of_a_version_with_another_class_number() {
        let mut root = vec![4];
        root.extend_from_slice(b"tree");
        root.extend_from_slice(&[5, 0, 0, 0, 0, 0]);
        root.extend_from_slice(&0x31u32.to_le_bytes());
        root.extend_from_slice(&[0x0d, 0x70, 0, 0, 0x00, 0, 0]);
        let math = imported_math(&[
            &root,
            &[10, 0x31, 0x0b, 0xc1, 0, 0, 0x80, 9],
            &[11, 0x31, 0x02, 0x0f, 0, 0, 0x64, 10, 0, 0, 2, 1, b'x'],
            &[12, 0x31, 0x02, 0x0f, 0, 0, 0xb4, 10, 0, 0, 2, 1, 1, b'2'],
        ]);
        assert_eq!(math, "\"x := 2\"");
    }

    #[test]
    fn makes_a_math_region_embedded_in_a_text_an_inline_math_run() {
        // "Let `x := 2` hold": the math region lies inside the text's box.
        let records: [&[u8]; 4] = [
            ROOT,
            &[2, 0x40, 0x40, 0x0b, 0xc1, 0, 0, 0x80, 1],
            &[3, 0x40, 0x40, 0x02, 0x0f, 0, 0, 0x64, 2, 0, 0, 2, 1, b'x'],
            &[
                4, 0x40, 0x40, 0x02, 0x0f, 0, 0, 0xb4, 2, 0, 0, 2, 1, 1, b'2',
            ],
        ];
        let file = binary_mcd_at(
            b"Let  hold",
            [24, 20, 520, 60],
            [60, 22, 100, 40],
            &records,
        );
        let imported = import_mcd_bytes(&file, "inline.mcd").unwrap();
        assert!(
            imported.text.contains("text: \"Let $x := 2$ hold\""),
            "{}",
            imported.text
        );
        assert!(!imported.text.contains("math:"), "{}", imported.text);
        assert_eq!(
            imported.report.regions_imported,
            imported.report.regions_total
        );
    }

    #[test]
    fn keeps_a_math_region_outside_the_text_box_a_region_of_its_own() {
        let records: [&[u8]; 4] = [
            ROOT,
            &[2, 0x40, 0x40, 0x0b, 0xc1, 0, 0, 0x80, 1],
            &[3, 0x40, 0x40, 0x02, 0x0f, 0, 0, 0x64, 2, 0, 0, 2, 1, b'x'],
            &[
                4, 0x40, 0x40, 0x02, 0x0f, 0, 0, 0xb4, 2, 0, 0, 2, 1, 1, b'2',
            ],
        ];
        let file = binary_mcd_at(
            b"Let  hold",
            [24, 20, 520, 40],
            [24, 60, 100, 80],
            &records,
        );
        let imported = import_mcd_bytes(&file, "outside.mcd").unwrap();
        assert!(
            imported.text.contains("text: \"Let  hold\""),
            "{}",
            imported.text
        );
        assert!(
            imported.text.contains("math: \"x := 2\""),
            "{}",
            imported.text
        );
    }

    #[test]
    fn reads_the_characters_of_a_symbol_font_run_as_the_signs_they_show() {
        // "g = 0, H¥" with `g` and `¥` in the Symbol font: γ and ∞.
        let text = b"g = 0, H\xa5";
        let mut file = binary_mcd(text, &[]);
        let end = find_bytes(&file, text, 0).unwrap() + text.len();
        let mut map: Vec<u8> = vec![0x01, 0x37, 0, 0];
        for v in [0x10u32, 7, 1, text.len() as u32] {
            map.extend_from_slice(&v.to_le_bytes());
        }
        let symbol: &[u8] = &[
            0x40, 0x0a, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 6, b'S', b'y',
            b'm', b'b', b'o', b'l', 0, 0, 0, 0, 0,
        ];
        let arial: &[u8] = &[0x7f, 5, b'A', b'r', b'i', b'a', b'l', 0, 0, 0, 0, 0];
        // Runs: `g` (Symbol), `= 0, H` (Arial), `¥` (Symbol).
        for (k, (len, props)) in [(1u32, symbol), (7, arial), (1, symbol)].iter().enumerate() {
            let id = 0x10 + 2 * k as u8;
            if k > 0 {
                map.push(id - 2);
            }
            map.extend_from_slice(&[id, 0x3c]);
            map.extend_from_slice(&len.to_le_bytes());
            map.extend_from_slice(&[id + 1, 0x38, 0x0f]);
            map.extend_from_slice(props);
        }
        file.splice(end..end, map);
        let imported = import_mcd_bytes(&file, "symbol.mcd").unwrap();
        assert!(imported.text.contains("γ = 0, H∞"), "{}", imported.text);
    }

    /// A small Windows metafile: a window of 100 x 50 at (0, 0) and one rectangle.
    fn small_wmf() -> Vec<u8> {
        // The window is set twice, as the reference application writes it; the second one is in
        // effect when the drawing starts.
        let records: [&[u16]; 10] = [
            &[0x020B, 0, 3],                 // SetWindowOrg y, x
            &[0x020C, 48, 95],               // SetWindowExt y, x
            &[0x0103, 8],                    // SetMapMode anisotropic
            &[0x0412, 48, 47, 95, 95],       // ScaleViewportExt
            &[0x020B, 0, 0],                 // SetWindowOrg y, x
            &[0x020C, 50, 100],              // SetWindowExt y, x
            &[0x041B, 40, 90, 10, 10],       // Rectangle bottom, right, top, left
            &[0x0A32, 30, 20, 1, 0, 0x0050], // ExtTextOut y, x, one character "P"
            // MoveTo y, x: the reference application parks the current position far outside the
            // drawing; it draws nothing.
            &[0x0214, (-30736i16) as u16, (-7672i16) as u16],
            &[0x0000], // end of file
        ];
        let mut body: Vec<u8> = Vec::new();
        for r in records {
            body.extend_from_slice(&((r.len() as u32) + 2).to_le_bytes());
            for v in r {
                body.extend_from_slice(&v.to_le_bytes());
            }
        }
        let words = (18 + body.len()) / 2;
        let mut wmf = vec![1, 0, 9, 0, 0, 3];
        wmf.extend_from_slice(&(words as u32).to_le_bytes());
        wmf.extend_from_slice(&[0, 0]); // objects
        wmf.extend_from_slice(&7u32.to_le_bytes()); // largest record
        wmf.extend_from_slice(&[0, 0]);
        wmf.extend_from_slice(&body);
        wmf
    }

    #[test]
    fn converts_the_metafile_of_a_picture_to_an_svg_image() {
        // Two pictures: the first one defines the classes `MetafileRegion` (id 8) and
        // `PictureRegion`, the second one names class 8.
        let mut file = binary_mcd(b"Diagram", &[]);
        file.push(14);
        file.extend_from_slice(b"MetafileRegion");
        file.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
        file.extend_from_slice(&8u32.to_le_bytes());
        file.push(13);
        file.extend_from_slice(b"PictureRegion");
        file.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
        file.extend_from_slice(&0x46u32.to_le_bytes());
        let wmf = small_wmf();
        for (prefix, id) in [
            (&[0x01u8, 0x40, 0x55][..], 2080i32),
            (&[0x08, 0x01, 0x40, 0x55], 2116),
        ] {
            file.extend_from_slice(prefix);
            for v in [472i32, 96, 672, 196, 472, 96, 0, id] {
                file.extend_from_slice(&v.to_le_bytes());
            }
            file.extend_from_slice(b"\x0bmcd_metafile");
            file.extend_from_slice(&(wmf.len() as u32).to_le_bytes());
            file.extend_from_slice(&wmf);
        }
        let imported = import_mcd_bytes(&file, "picture.mcd").unwrap();
        assert!(
            !imported
                .report
                .issues
                .iter()
                .any(|i| i.code == "picture-not-imported"),
            "{:?}",
            imported.report.issues
        );
        // Both pictures, at their box size (200 x 100 px = 150 x 75 pt), share one resource.
        assert_eq!(
            imported.text.matches("resource: img1").count(),
            2,
            "{}",
            imported.text
        );
        assert!(
            imported.text.contains("size: [150, 75]"),
            "{}",
            imported.text
        );
        assert!(imported.text.contains("media: svg"), "{}", imported.text);
        // The view box is the metafile's window.
        assert!(
            imported.text.contains("viewBox=\"0 0 100 50\""),
            "{}",
            imported.text
        );
        assert!(imported.text.contains("<rect"), "{}", imported.text);
    }

    /// A file whose text has the paragraph properties `props`, and whose document defines the
    /// styles Normal (id 5), Heading 1 (6) and Title (7).
    fn styled_text(text: &[u8], props: &[u8]) -> Vec<u8> {
        let mut file = binary_mcd(text, &[]);
        let mut styles: Vec<u8> = Vec::new();
        styles.push(9);
        styles.extend_from_slice(b"TextStyle");
        styles.extend_from_slice(&[0, 0, 0, 0, 0, 0, 5, b'A', b'r', b'i', b'a', b'l', 0, 1]);
        styles.extend_from_slice(b"\x06Normal\x00\x01");
        for (id, name) in [(6u8, &b"Heading 1"[..]), (7, &b"Title"[..])] {
            styles.extend_from_slice(&[id, 0x3e, 0x02, 0x40, 0, 0, 0, 0]);
            styles.push(name.len() as u8);
            styles.extend_from_slice(name);
            styles.extend_from_slice(&[0, 0]);
        }
        styles.push(15);
        styles.extend_from_slice(b"font_style_list");
        file.splice(18..18, styles);
        let end = find_bytes(&file, text, 0).unwrap() + text.len();
        let mut map = vec![0x20, 0x3c];
        map.extend_from_slice(&(text.len() as u32).to_le_bytes());
        map.extend_from_slice(&[0x21, 0x3a, 0x01, 0x40, 0x57]);
        map.extend_from_slice(props);
        file.splice(end..end, map);
        file
    }

    #[test]
    fn imports_the_title_style_and_the_centre_alignment_of_a_paragraph() {
        // Fields 0, 1 and 3 left out (mask 0b): field 4, the alignment, is 2.
        let props = [
            0x0b, 0xff, 0xff, 0xff, 0xff, 2, 0, 0, 0, 0xff, 0xff, 0xff, 0xff, 0, 0, 0, 0, 3, 7, 0,
            0,
        ];
        let imported = import_mcd_bytes(&styled_text(b"Optimal control", &props), "t.mcd").unwrap();
        assert!(
            imported
                .text
                .contains("{style=title}{align=center}Optimal control"),
            "{}",
            imported.text
        );
    }

    #[test]
    fn imports_a_heading_paragraph_style() {
        // Every field left out (mask 3f).
        let props = [0x3f, 0, 0, 0, 0, 3, 6, 0, 0];
        let imported = import_mcd_bytes(&styled_text(b"The plant", &props), "h.mcd").unwrap();
        assert!(
            imported.text.contains("{style=heading1}The plant"),
            "{}",
            imported.text
        );
        assert!(!imported.text.contains("{align="), "{}", imported.text);
    }

    #[test]
    fn imports_the_size_and_the_bold_written_on_a_text() {
        // "Solution next": `Solution` at 12 pt bold (fields 0, 1 and 4; mask 6c), the rest plain.
        let text = b"Solution next";
        let mut file = binary_mcd(text, &[]);
        let end = find_bytes(&file, text, 0).unwrap() + text.len();
        let mut map: Vec<u8> = vec![0x01, 0x37, 0, 0];
        for v in [0x10u32, 8, 1, text.len() as u32] {
            map.extend_from_slice(&v.to_le_bytes());
        }
        let bold_12: &[u8] = &[
            0x6c, 12, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 5, b'A', b'r', b'i', b'a', b'l', 0, 0, 0, 0,
            0,
        ];
        let plain: &[u8] = &[0x7f, 0, 0, 0, 0, 0, 0];
        for (k, (len, props)) in [(8u32, bold_12), (5, plain)].iter().enumerate() {
            let id = 0x10 + 2 * k as u8;
            map.extend_from_slice(&[id, 0x3c]);
            map.extend_from_slice(&len.to_le_bytes());
            map.extend_from_slice(&[id + 1, 0x38, 0x0f]);
            map.extend_from_slice(props);
        }
        file.splice(end..end, map);
        let imported = import_mcd_bytes(&file, "bold.mcd").unwrap();
        assert!(
            imported.text.contains("{size=12}**Solution**{size} next"),
            "{}",
            imported.text
        );
    }

    #[test]
    fn keeps_the_parentheses_that_group_a_sum_in_a_product() {
        // `a·(b + c)`: product, parentheses, sum.
        let records: [&[u8]; 7] = [
            ROOT,
            &[2, 0x40, 0x40, 0x06, 0xca, 0, 0, 0x80, 1],
            &[3, 0x40, 0x40, 0x02, 0x0f, 0, 0, 0x64, 2, 0, 0, 2, 1, b'a'],
            &[4, 0x40, 0x40, 0x8e, 0x70, 0, 0, 0x80, 2],
            &[5, 0x40, 0x40, 0x89, 0xc7, 0, 0, 0x80, 4],
            &[6, 0x40, 0x40, 0x02, 0x0f, 0, 0, 0x64, 5, 0, 0, 2, 1, b'b'],
            &[7, 0x40, 0x40, 0x02, 0x0f, 0, 0, 0xe4, 5, 0, 0, 2, 1, b'c'],
        ];
        let imported = import_mcd_bytes(&binary_mcd(b"Product", &records), "parens.mcd").unwrap();
        assert!(
            imported.text.contains("math: \"a·(b + c)\""),
            "{}",
            imported.text
        );
    }
}
