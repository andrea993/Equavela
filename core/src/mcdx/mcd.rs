//! Import of legacy `.mcd` worksheets (unencrypted text and binary formats) into an Equavela
//! worksheet. Encrypted `.mcd` files are detected by their header and rejected with a message
//! asking the user to convert them to `.xmcd` first.

use super::{round2, xmcd::windows_1252, ImportError, ImportReport, Imported, Placement};
use crate::ast::{
    Arg, BinaryOp, BoundGlyph, Bounds, Branch, BranchKind, Expr, ExprKind, Ident, ImagUnit,
    KeywordGroup, LimitSide, Name, Param, Segment, Span, Statement, StatementKind, Stmt, StmtKind,
    Tail, Target, TargetKind,
};
use crate::graph::Region;
use crate::layout::{Margins, PageSetup, TextRegion};
use crate::plot::{AxisLimit, PlotAxis, PlotRegion, PlotSpec, PlotTrace};
use crate::project::{CalculationSettings, DocumentId, DocumentRegion, ProjectDocument};
use crate::richtext::{Paragraph, ParagraphAlign, ParagraphStyle, RichText, Run, TextRun};
use crate::syntax::print_statement;
use crate::worksheet_writer::write_document;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

/// One grid step in legacy text `.mcd` worksheets is 6 pt (matching `.xmcd` conversion).
const GRID_PT: f64 = 6.0;

/// Legacy format family detected from the file header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McdFormat {
    /// Unencrypted ASCII text `.mcd` (`.MCAD 301..304... ` or `.MCD 25000 ...`).
    Text,
    /// Unencrypted binary object-stream `.mcd` (`.MCAD 306..310\x0c`).
    Binary,
    /// Encrypted or compressed `.mcd` (`.MCDCOMPRESSION`, `.MCAD 31005+`, `.MCAD 311+`, `.MCAD 312+`).
    Encrypted,
    /// Not a recognized `.mcd` file.
    Unknown,
}

/// Classifies a `.mcd` file from its leading bytes.
pub fn detect_mcd_format(bytes: &[u8]) -> McdFormat {
    if bytes.starts_with(b".MCDCOMPRESSION") {
        return McdFormat::Encrypted;
    }
    if bytes.starts_with(b".MCD ") {
        return McdFormat::Text;
    }
    if let Some(rest) = bytes.strip_prefix(b".MCAD ") {
        let digits_len = rest.iter().take_while(|b| b.is_ascii_digit()).count();
        if digits_len >= 6 {
            let version = std::str::from_utf8(&rest[..digits_len])
                .ok()
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0);
            let after = rest.get(digits_len).copied();
            // Later versions are encrypted, whatever byte follows the version.
            if after == Some(b' ') && version < 306_000_000 {
                return McdFormat::Text;
            }
            if after == Some(0x0c) && version <= 310_000_000 {
                return McdFormat::Binary;
            }
            return McdFormat::Encrypted;
        }
    }
    McdFormat::Unknown
}

/// Imports the `.mcd` worksheet at `path`.
pub fn import_mcd(path: &Path) -> Result<Imported, ImportError> {
    let bytes = std::fs::read(path).map_err(|error| ImportError::Io {
        path: path.display().to_string(),
        message: error.to_string(),
    })?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    import_mcd_bytes(&bytes, &name)
}

/// Imports a `.mcd` worksheet held in memory; `name` is used in messages only.
pub fn import_mcd_bytes(bytes: &[u8], name: &str) -> Result<Imported, ImportError> {
    match detect_mcd_format(bytes) {
        McdFormat::Encrypted => Err(ImportError::NotMcd {
            name: name.to_owned(),
            reason: "this .mcd file is encrypted and cannot be imported directly; convert it to .xmcd first and then import the .xmcd file".to_owned(),
        }),
        McdFormat::Unknown => Err(ImportError::NotMcd {
            name: name.to_owned(),
            reason: "unrecognized .mcd file header".to_owned(),
        }),
        McdFormat::Binary => super::mcd_binary::import_binary_mcd(bytes, name),
        McdFormat::Text => import_text_mcd(bytes, name),
    }
}

// ---- Text .mcd importer ----------------------------------------------------------------------

fn decode_latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| b as char).collect()
}

/// The character of a byte of a `.MCD` file, which was written under DOS (code page 437): Greek
/// letters, accented letters and the line drawing signs. Four codes are operators in a formula and
/// keep the meaning they have in the other text files: the caller decodes names and texts only.
fn dos_char(ch: char) -> char {
    const HIGH: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜ¢£¥₧ƒáíóúñÑªº¿⌐¬½¼¡«»░▒▓│┤╡╢╖╕╣║╗╝╜╛┐└┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀αβΓπΣσμτΦΘΩδ∞φε∩≡±≥≤⌠⌡÷≈°∙·√ⁿ²■\u{a0}";
    match u32::from(ch) {
        code @ 0x80..=0xff => HIGH.chars().nth(code as usize - 0x80).unwrap_or(ch),
        _ => ch,
    }
}

fn import_text_mcd(bytes: &[u8], _name: &str) -> Result<Imported, ImportError> {
    let raw = decode_latin1(bytes);
    // Names and texts of a `.MCD` file are in the DOS code page; the operators are not.
    let dos = bytes.starts_with(b".MCD ");
    let lines: Vec<&str> = raw.split('\n').map(|l| l.trim_end_matches('\r')).collect();
    let mut report = ImportReport::default();
    let mut page = PageSetup::default();
    let mut settings_map = BTreeMap::<String, String>::new();
    let mut origin: Option<i64> = None;
    let mut tol: Option<f64> = None;
    let mut precision: Option<u32> = None;
    let mut regions: Vec<DocumentRegion> = Vec::new();
    let mut cum_x: i64 = 0;
    let mut cum_y: i64 = 0;
    let mut next_id: u32 = 1;
    let mut known = KnownRanges::default();
    let mut resources = crate::image::Resources::new();
    let mut i = 0usize;

    while i < lines.len() {
        let line = lines[i];
        // The attributes of the next region, `.ATT` to `.ATT_END`: a link to another document, and
        // the text the status bar shows over it.
        if let Some(target) = [".GOTO ", ".LINK ", ".POPUP "]
            .iter()
            .find_map(|command| line.strip_prefix(command))
        {
            report.issue(
                "link-not-imported",
                None,
                format!("the hyperlink to `{}` is not imported", target.trim()),
            );
            i += 1;
            continue;
        }
        if let Some(rest) = line.strip_prefix(".INC ") {
            // The region after it is placed from this one.
            let (dy, dx, _) = parse_region_coords(rest);
            cum_y += dy;
            cum_x += dx;
            report.regions_total += 1;
            report.issue(
                "region-not-imported",
                None,
                "the reference to another worksheet is not imported",
            );
            i += 1;
            continue;
        }
        if let Some(rest) = line.strip_prefix(".CMD ") {
            parse_cmd(
                rest.trim(),
                &mut page,
                &mut origin,
                &mut tol,
                &mut precision,
            );
            known.origin = origin.unwrap_or(0);
            i += 1;
            continue;
        }
        if let Some(rest) = line.strip_prefix(".TXT ") {
            let (dy, dx, explicit_id) = parse_region_coords(rest);
            cum_y += dy;
            cum_x += dx;
            let mut body_lines = Vec::new();
            i += 1;
            while i < lines.len() && !is_directive(lines[i]) {
                body_lines.push(lines[i]);
                i += 1;
            }
            report.regions_total += 1;
            let (width_pt, text_body) = extract_text_body(&body_lines);
            let rich = if text_body.trim_start().starts_with("{\\rtf") {
                rtf_rich_text(&text_body)
            } else {
                let text_body: String = if dos {
                    text_body.chars().map(dos_char).collect()
                } else {
                    text_body
                };
                let paragraphs: Vec<Paragraph> = text_body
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
                RichText(if paragraphs.is_empty() {
                    vec![Paragraph::default()]
                } else {
                    paragraphs
                })
            };
            let id = make_region_id(explicit_id, &mut next_id, &regions);
            let placed = place_grid(&page, cum_x, cum_y);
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
            continue;
        }
        if let Some(rest) = line.strip_prefix(".EQN ") {
            let (dy, dx, explicit_id) = parse_region_coords(rest);
            cum_y += dy;
            cum_x += dx;
            let mut eqn_lines = Vec::new();
            i += 1;
            while i < lines.len() && !is_directive(lines[i]) {
                eqn_lines.push(lines[i]);
                i += 1;
            }
            if eqn_lines.is_empty() {
                continue;
            }
            // Long `.EQN` records wrap across multiple lines at ~255 bytes until `\x11`.
            let mut joined = String::new();
            for l in &eqn_lines {
                if let Some(pos) = l.find('\x11') {
                    joined.push_str(&l[..pos]);
                    break;
                }
                joined.push_str(l);
            }
            if dos {
                joined = joined
                    .chars()
                    .map(|c| if is_operator_code(c) { c } else { dos_char(c) })
                    .collect();
            }
            let mut expr_raw = joined.trim_end();
            let enabled = if let Some(stripped) = expr_raw.strip_prefix('\x1f') {
                expr_raw = stripped;
                false
            } else {
                true
            };
            if expr_raw.is_empty() {
                continue;
            }
            report.regions_total += 1;
            let id = make_region_id(explicit_id, &mut next_id, &regions);
            let placed = place_grid(&page, cum_x, cum_y);

            match super::picture::read(&eqn_lines) {
                Some(Ok(picture)) => {
                    if picture.embedded {
                        report.note(
                            "embedded-object-as-picture",
                            Some(&id),
                            "the embedded object is imported as the picture it shows, and cannot be edited",
                        );
                    }
                    regions.push(DocumentRegion::Image(crate::image::ImageRegion {
                        id,
                        page: placed.page,
                        x: placed.x,
                        y: placed.y,
                        enabled,
                        resource: super::picture::store(&mut resources, picture.resource),
                        size: picture.size,
                    }));
                    report.regions_imported += 1;
                    continue;
                }
                Some(Err(reason)) => {
                    report.issue(
                        "picture-not-imported",
                        Some(&id),
                        format!("the picture was not imported: {reason}"),
                    );
                    continue;
                }
                None => {}
            }
            if expr_raw.contains("{57}\x1b") {
                report.issue(
                    "plot-3d-not-imported",
                    Some(&id),
                    "3D plot was not imported",
                );
                continue;
            }

            // 2D XY plot (`y_max&y_min&y_exprs@x_max&x_min&x_expr`)
            if let Some(plot) = try_parse_xy_plot(expr_raw) {
                regions.push(DocumentRegion::Plot(Box::new(PlotRegion {
                    id,
                    page: placed.page,
                    x: placed.x,
                    y: placed.y,
                    enabled,
                    plot,
                    view: None,
                })));
                report.regions_imported += 1;
                continue;
            }

            match parse_mcd_equation(expr_raw, &known) {
                Ok(mut stmt) => {
                    if enabled {
                        known.note(&stmt);
                    }
                    // The parser drops the parentheses: normalization puts back those the
                    // grouping needs.
                    crate::syntax::normalize_statement(&mut stmt);
                    let printed = print_statement(&stmt);
                    match crate::syntax::parse_statement(&printed) {
                        Ok(validated) => {
                            regions.push(DocumentRegion::Math(Box::new(Region {
                                id,
                                page: placed.page,
                                x: placed.x,
                                y: placed.y,
                                enabled,
                                statement: Arc::new(validated),
                            })));
                            report.regions_imported += 1;
                        }
                        Err(err) => {
                            report.issue(
                                "math-unsupported",
                                Some(&id),
                                format!("math expression could not be represented ({err})"),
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
            continue;
        }
        i += 1;
    }

    if let Some(v) = origin {
        settings_map.insert("ORIGIN".into(), v.to_string());
    }
    if let Some(v) = tol {
        settings_map.insert("TOL".into(), v.to_string());
    }
    if let Some(p) = precision {
        settings_map.insert("format.precision".into(), p.to_string());
    }

    super::implicit::complete(&mut regions, &mut report);
    super::syms::free_symbolic_names(&mut regions, false, &mut report);
    super::redefine::rename_redefined_functions(&mut regions, &mut report);
    let document = ProjectDocument {
        id: DocumentId::new("Imported.eqv").expect("a plain file name is a valid id"),
        content_hash: "import".into(),
        settings: CalculationSettings {
            values: settings_map,
        },
        environment: None,
        page,
        result_formats: Default::default(),
        numeric_options: Default::default(),
        math_breaks: Default::default(),
        resources,
        assets: Default::default(),
        page_breaks: Vec::new(),
        regions: regions.into_iter().map(Arc::new).collect(),
    };

    let text = write_document(&document).map_err(|e| ImportError::Write(e.to_string()))?;
    let text = crate::worksheet_file::rebind_plain_names(&text).map_err(ImportError::Write)?;
    Ok(Imported { text, report })
}

fn is_directive(line: &str) -> bool {
    line.starts_with(".MCAD ")
        || line.starts_with(".MCD ")
        || line.starts_with(".CMD ")
        || line.starts_with(".TXT ")
        || line.starts_with(".EQN ")
        || line.starts_with(".ATT")
        || line.starts_with(".INC")
        || line.starts_with(".STATUS")
        || line.starts_with(".GOTO")
        || line.starts_with(".LINK")
        || line.starts_with(".POPUP")
}

fn parse_cmd(
    rest: &str,
    page: &mut PageSetup,
    origin: &mut Option<i64>,
    tol: &mut Option<f64>,
    precision: &mut Option<u32>,
) {
    let parts: Vec<&str> = rest.split_whitespace().collect();
    if parts.is_empty() {
        return;
    }
    match parts[0] {
        "SET" if parts.len() >= 3 => match parts[1] {
            "ORIGIN" => {
                if let Ok(v) = parts[2].parse::<i64>() {
                    *origin = Some(v);
                }
            }
            "TOL" => {
                if let Ok(v) = parts[2].parse::<f64>() {
                    if v.is_finite() && v > 0.0 {
                        *tol = Some(v);
                    }
                }
            }
            _ => {}
        },
        "FORMAT" => {
            for token in &parts[1..] {
                if let Some(val) = token.strip_prefix("pr=") {
                    if let Ok(p) = val.parse::<u32>() {
                        *precision = Some(p.min(15));
                    }
                }
            }
        }
        "PRINT_SETUP" if parts.len() >= 5 => {
            let nums: Vec<f64> = parts[1..5].iter().filter_map(|s| s.parse().ok()).collect();
            if nums.len() == 4 && nums.iter().all(|v| v.is_finite() && *v >= 0.0 && *v <= 4.0) {
                page.margins = Margins {
                    top: round2(nums[0] * 72.0),
                    bottom: round2(nums[1] * 72.0),
                    left: round2(nums[2] * 72.0),
                    right: round2(nums[3] * 72.0),
                };
            }
        }
        _ => {}
    }
}

fn parse_region_coords(rest: &str) -> (i64, i64, Option<String>) {
    let parts: Vec<&str> = rest.split_whitespace().collect();
    let dy = parts
        .first()
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    let dx = parts
        .get(1)
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    let id = parts
        .get(2)
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|&n| n > 0)
        .map(|n| format!("r{n}"));
    (dy, dx, id)
}

fn make_region_id(
    explicit: Option<String>,
    next_id: &mut u32,
    existing: &[DocumentRegion],
) -> String {
    if let Some(id) = explicit {
        if !existing.iter().any(|r| r.id() == id) {
            return id;
        }
    }
    loop {
        let candidate = format!("r{}", *next_id);
        *next_id += 1;
        if !existing.iter().any(|r| r.id() == candidate) {
            return candidate;
        }
    }
}

fn place_grid(page: &PageSetup, cum_x: i64, cum_y: i64) -> Placement {
    let x_pt = (cum_x.max(0) as f64) * GRID_PT;
    let y_pt = (cum_y.max(0) as f64) * GRID_PT;
    let content_h = page.content_height().max(72.0);
    let page_idx = (y_pt / content_h).floor() as u32;
    Placement {
        page: page_idx + 1,
        x: round2(page.margins.left + x_pt),
        y: round2(page.margins.top + (y_pt - (page_idx as f64) * content_h)),
    }
}

fn extract_text_body(lines: &[&str]) -> (Option<f64>, String) {
    let mut start = 0;
    let mut width_pt = None;
    if let Some(first) = lines.first() {
        if let Some(rest) = first.strip_prefix("Cg ") {
            start = 1;
            if let Some(w) = rest
                .split(',')
                .next()
                .and_then(|s| s.trim_start_matches('a').parse::<f64>().ok())
            {
                if w.is_finite() && (24.0..=720.0).contains(&w) {
                    width_pt = Some(round2(w * 6.0).min(468.0));
                }
            }
        }
    }
    (width_pt, lines[start..].join("\n"))
}

// ---- 2D XY Plot parser -----------------------------------------------------------------------

fn try_parse_xy_plot(raw: &str) -> Option<PlotSpec> {
    let at_pos = find_top_level_char(raw, '@')?;
    let y_part = &raw[..at_pos];
    let x_part = &raw[at_pos + 1..];
    if !y_part.contains('&') && !x_part.contains('&') {
        return None;
    }
    let (y_max, y_min, y_exprs) = split_plot_axis(y_part);
    let (x_max, x_min, x_exprs) = split_plot_axis(x_part);
    let x_list = split_top_level_commas(x_exprs);
    let y_list = split_top_level_commas(y_exprs);
    if y_list.is_empty() {
        return None;
    }
    let mut spec = PlotSpec::new_xy();
    spec.axes.x = PlotAxis {
        min: parse_plot_limit(x_min),
        max: parse_plot_limit(x_max),
        ..spec.axes.x
    };
    spec.axes.y = PlotAxis {
        min: parse_plot_limit(y_min),
        max: parse_plot_limit(y_max),
        ..spec.axes.y
    };
    let template = spec.traces.pop().unwrap();
    for (idx, y_raw) in y_list.iter().enumerate() {
        let x_raw = x_list
            .get(idx)
            .or_else(|| x_list.first())
            .copied()
            .unwrap_or("");
        let y_src = parse_mcd_expr_to_source(y_raw);
        let x_src = parse_mcd_expr_to_source(x_raw);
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

fn split_plot_axis(part: &str) -> (&str, &str, &str) {
    let mut parts = Vec::new();
    let mut depth = 0i32;
    let mut start = 0usize;
    let bytes = part.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b'(' | b'{' => depth += 1,
            b')' | b'}' => depth = (depth - 1).max(0),
            b'&' if depth == 0 => {
                parts.push(&part[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&part[start..]);
    match parts.len() {
        0 => ("", "", ""),
        1 => ("", "", parts[0]),
        2 => (parts[0], "", parts[1]),
        _ => (parts[0], parts[1], parts[parts.len() - 1]),
    }
}

fn parse_plot_limit(raw: &str) -> Option<AxisLimit> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "_n_u_l_l_" {
        return None;
    }
    if let Ok(v) = trimmed.parse::<f64>() {
        if v.is_finite() {
            return Some(AxisLimit::Value(v));
        }
    }
    let src = parse_mcd_expr_to_source(trimmed);
    if src.is_empty() {
        None
    } else {
        Some(AxisLimit::Expression(src))
    }
}

fn parse_mcd_expr_to_source(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "_n_u_l_l_" {
        return String::new();
    }
    match parse_mcd_expr(trimmed) {
        Ok(expr) => {
            let mut stmt = Statement::synth(StatementKind::ExprRegion { expr });
            crate::syntax::normalize_statement(&mut stmt);
            print_statement(&stmt)
        }
        Err(_) => String::new(),
    }
}

fn find_top_level_char(s: &str, needle: char) -> Option<usize> {
    let mut depth = 0i32;
    let mut in_str = false;
    for (i, ch) in s.char_indices() {
        if in_str {
            if ch == '"' {
                in_str = false;
            }
            continue;
        }
        match ch {
            '(' | '{' => depth += 1,
            ')' | '}' => depth = (depth - 1).max(0),
            c if c == needle && depth == 0 => return Some(i),
            _ => {}
        }
    }
    None
}

fn split_top_level_commas(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut start = 0usize;
    for (i, ch) in s.char_indices() {
        match ch {
            '(' | '{' => depth += 1,
            ')' | '}' => depth = (depth - 1).max(0),
            ',' if depth == 0 => {
                out.push(s[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    let tail = s[start..].trim();
    if !tail.is_empty() || !out.is_empty() {
        out.push(tail);
    }
    out
}

// ---- Math expression parser for text `.mcd` --------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(String),
    Imag(String, ImagUnit),
    Ident(Name),
    /// `{rows,cols}` before `\xf6`-separated matrix cells.
    MatrixHead(usize, usize),
    MatrixSep,
    /// `{code}\x1b` escape operator.
    Esc(u32),
    Plus,
    Minus,
    Star,
    Slash,
    Caret,
    Bang,
    Percent,
    Colon,
    Tilde,
    Eq,
    Question,
    Semi,
    Comma,
    LParen,
    RParen,
    LBracket,
    /// The complex conjugate, written after its operand.
    RBracket,
    Pipe,
    Backslash,
    Dollar,
    Hash,
    Backtick,
    Amp,
    Quote,
    Lt,
    Gt,
    BoolEq, // 0xf7
    Le,     // 0xf3
    Ge,     // 0xf2
    Eof,
}

/// The character a letter of the Symbol font draws: Greek letters for Latin ones.
pub(super) fn symbol_font_char(ch: char) -> Option<&'static str> {
    match ch {
        'a' => Some("α"),
        'b' => Some("β"),
        'c' => Some("χ"),
        'd' => Some("δ"),
        'e' => Some("ε"),
        'f' => Some("φ"),
        'g' => Some("γ"),
        'h' => Some("η"),
        'i' => Some("ι"),
        'j' => Some("ϕ"),
        'k' => Some("κ"),
        'l' => Some("λ"),
        'm' => Some("μ"),
        'n' => Some("ν"),
        'o' => Some("ο"),
        'p' => Some("π"),
        'q' => Some("θ"),
        'r' => Some("ρ"),
        's' => Some("σ"),
        't' => Some("τ"),
        'u' => Some("υ"),
        'v' => Some("ϖ"),
        'w' => Some("ω"),
        'x' => Some("ξ"),
        'y' => Some("ψ"),
        'z' => Some("ζ"),
        'A' => Some("Α"),
        'B' => Some("Β"),
        'C' => Some("Χ"),
        'D' => Some("Δ"),
        'E' => Some("Ε"),
        'F' => Some("Φ"),
        'G' => Some("Γ"),
        'H' => Some("Η"),
        'I' => Some("Ι"),
        'J' => Some("ϑ"),
        'K' => Some("Κ"),
        'L' => Some("Λ"),
        'M' => Some("Μ"),
        'N' => Some("Ν"),
        'O' => Some("Ο"),
        'P' => Some("Π"),
        'Q' => Some("Θ"),
        'R' => Some("Ρ"),
        'S' => Some("Σ"),
        'T' => Some("Τ"),
        'U' => Some("Υ"),
        'V' => Some("ς"),
        'W' => Some("Ω"),
        'X' => Some("Ξ"),
        'Y' => Some("Ψ"),
        'Z' => Some("Ζ"),
        '\u{00a5}' => Some("∞"),
        '\u{00b0}' => Some("°"),
        _ => None,
    }
}

pub(super) fn decode_mcd_name(raw: &str) -> Name {
    let mut segments: Vec<Segment> = Vec::new();
    let mut current = String::new();
    let mut subscript = false;
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '\\' && i + 1 < chars.len() {
            let next = chars[i + 1];
            if let Some(greek) = symbol_font_char(next) {
                current.push_str(greek);
            } else {
                current.push(next);
            }
            i += 2;
            continue;
        }
        if ch == '.' && !subscript && !current.is_empty() && i + 1 < chars.len() {
            segments.push(Segment {
                text: std::mem::take(&mut current),
                subscript: false,
            });
            subscript = true;
            i += 1;
            continue;
        }
        if ch == '.' && subscript {
            current.push('.');
        } else if ch == '\'' {
            current.push('\'');
        } else if ch == '\u{00a5}' {
            current.push('∞');
        } else if ch == '\u{00a3}' {
            current.push('\'');
        } else if ch.is_alphanumeric() || ch == '_' || ch == '′' || ch == '%' || ch == '°' {
            current.push(ch);
        } else {
            current.push('_');
        }
        i += 1;
    }
    if !current.is_empty() || segments.is_empty() {
        if current.is_empty() {
            current.push('_');
        }
        segments.push(Segment {
            text: current,
            subscript,
        });
    }
    // Equavela's parser only accepts `.sub` when `sub` begins with a letter or digit.
    // Merge any subscript segment starting with another character back into the base.
    if segments.len() == 2 && segments[1].subscript {
        let starts_ok = segments[1]
            .text
            .chars()
            .next()
            .is_some_and(|c| c.is_alphanumeric());
        if !starts_ok {
            let tail = segments.pop().unwrap().text;
            segments[0].text.push_str(&tail);
        }
    }
    Name {
        segments,
        label: None,
    }
}

/// The codes above ASCII that are operators in a formula: `ö` separates the cells of a matrix,
/// `÷` is the Boolean equality, `ó` is `≤` and `ò` is `≥`.
fn is_operator_code(ch: char) -> bool {
    matches!(ch, '\u{00f6}' | '\u{00f7}' | '\u{00f3}' | '\u{00f2}')
}

fn tokenize(input: &str) -> Result<Vec<Tok>, String> {
    let chars: Vec<char> = input.chars().collect();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if ch.is_ascii_whitespace() || ch == '\x11' {
            i += 1;
            continue;
        }
        if ch == '{' {
            if let Some(close) = chars[i + 1..].iter().position(|&c| c == '}') {
                let end = i + 1 + close;
                let inner: String = chars[i + 1..end].iter().collect();
                let after = end + 1;
                if chars.get(after) == Some(&'\x1b') {
                    let code = inner.trim().parse::<u32>().unwrap_or(0);
                    out.push(Tok::Esc(code));
                    i = after + 1;
                    continue;
                }
                if chars[after..].starts_with(&['N', 'A', 'M', 'E']) {
                    let name_part = inner.split_once(':').map(|(_, r)| r).unwrap_or(&inner);
                    out.push(Tok::Ident(decode_mcd_name(name_part)));
                    i = after + 4;
                    continue;
                }
                if let Some((r, c)) = inner.split_once(',') {
                    if let (Ok(rows), Ok(cols)) =
                        (r.trim().parse::<usize>(), c.trim().parse::<usize>())
                    {
                        out.push(Tok::MatrixHead(rows, cols));
                        i = after;
                        continue;
                    }
                }
                if inner
                    .trim()
                    .chars()
                    .all(|c| c.is_ascii_digit() || c == ' ' || c == '-')
                {
                    i = after;
                    continue;
                }
                out.push(Tok::Ident(decode_mcd_name(&inner)));
                i = after;
                continue;
            }
        }
        if ch.is_ascii_digit()
            || (ch == '.' && chars.get(i + 1).is_some_and(|c| c.is_ascii_digit()))
        {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            if i < chars.len() && (chars[i] == 'e' || chars[i] == 'E') {
                let save = i;
                i += 1;
                if i < chars.len() && (chars[i] == '+' || chars[i] == '-') {
                    i += 1;
                }
                if i < chars.len() && chars[i].is_ascii_digit() {
                    while i < chars.len() && chars[i].is_ascii_digit() {
                        i += 1;
                    }
                } else {
                    i = save;
                }
            }
            let mut text: String = chars[start..i].iter().collect();
            if text.ends_with('.') {
                text.push('0');
            }
            if i < chars.len()
                && (chars[i] == 'i' || chars[i] == 'j')
                && !chars
                    .get(i + 1)
                    .is_some_and(|c| c.is_ascii_alphanumeric() || *c == '_')
            {
                let unit = if chars[i] == 'j' {
                    ImagUnit::J
                } else {
                    ImagUnit::I
                };
                i += 1;
                out.push(Tok::Imag(text, unit));
            } else {
                out.push(Tok::Num(text));
            }
            continue;
        }
        if (ch.is_alphabetic() || ch == '_' || ch == '∞') && !is_operator_code(ch) {
            let start = i;
            while i < chars.len()
                && ((chars[i].is_alphanumeric() && !is_operator_code(chars[i]))
                    || chars[i] == '_'
                    || chars[i] == '.'
                    || chars[i] == '\'')
            {
                i += 1;
            }
            let text: String = chars[start..i].iter().collect();
            if text == "_n_u_l_l_" {
                out.push(Tok::Ident(Name::plain("_n_u_l_l_")));
            } else {
                out.push(Tok::Ident(decode_mcd_name(&text)));
            }
            continue;
        }
        let tok = match ch {
            '\u{00f6}' => Tok::MatrixSep,
            '\u{00f7}' => Tok::BoolEq,
            '\u{00f3}' => Tok::Le,
            '\u{00f2}' => Tok::Ge,
            '+' => Tok::Plus,
            '-' => Tok::Minus,
            '*' => Tok::Star,
            '/' => Tok::Slash,
            '^' => Tok::Caret,
            '!' => Tok::Bang,
            '%' => Tok::Percent,
            ':' => Tok::Colon,
            '~' => Tok::Tilde,
            '=' => Tok::Eq,
            '?' => Tok::Question,
            ';' => Tok::Semi,
            ',' => Tok::Comma,
            '(' => Tok::LParen,
            ')' => Tok::RParen,
            '[' => Tok::LBracket,
            ']' => Tok::RBracket,
            '|' => Tok::Pipe,
            '\\' => Tok::Backslash,
            '$' => Tok::Dollar,
            '#' => Tok::Hash,
            '`' => Tok::Backtick,
            '&' => Tok::Amp,
            '"' => Tok::Quote,
            '<' => Tok::Lt,
            '>' => Tok::Gt,
            other => return Err(format!("unexpected character `{other}`")),
        };
        out.push(tok);
        i += 1;
    }
    out.push(Tok::Eof);
    Ok(out)
}

fn parse_mcd_equation(raw: &str, known: &KnownRanges) -> Result<Statement, String> {
    let toks = tokenize(raw)?;
    let mut p = Parser {
        toks,
        pos: 0,
        depth: 0,
        known: known.clone(),
    };
    let statement = p.parse_statement()?;
    p.expect_end()?;
    Ok(statement)
}

fn parse_mcd_expr(raw: &str) -> Result<Expr, String> {
    let toks = tokenize(raw)?;
    let mut p = Parser {
        toks,
        pos: 0,
        depth: 0,
        known: KnownRanges::default(),
    };
    let expr = p.parse_expr()?;
    p.expect_end()?;
    Ok(expr)
}

/// The sum of the elements of a vector, drawn as a summation without an index.
pub(super) fn vector_sum(vector: Expr) -> Expr {
    Expr::synth(ExprKind::Call {
        callee: Box::new(Expr::synth(ExprKind::Ident {
            name: Name::plain("vsum"),
        })),
        args: vec![Arg::Expr { expr: vector }],
    })
}

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
    depth: usize,
    known: KnownRanges,
}

/// What the definitions above a region say about the indices it uses.
#[derive(Clone, Default)]
struct KnownRanges {
    /// `ORIGIN`, the index of the first element of an array.
    origin: i64,
    /// The first value of each range variable whose range starts at a whole number, step 1.
    starts: std::collections::HashMap<Name, i64>,
}

impl KnownRanges {
    fn note(&mut self, statement: &Statement) {
        let (StatementKind::Define { target, rhs, .. }
        | StatementKind::GlobalDefine { target, rhs }) = &statement.kind
        else {
            return;
        };
        let TargetKind::Ident { name } = &target.kind else {
            return;
        };
        if name.as_simple() == Some("ORIGIN") {
            if let Some(value) = whole_number(rhs) {
                self.origin = value;
            }
            return;
        }
        let start = match &rhs.kind {
            ExprKind::Range {
                first,
                second: None,
                ..
            } => match &first.kind {
                ExprKind::Ident { name } if name.as_simple() == Some("ORIGIN") => Some(self.origin),
                _ => whole_number(first),
            },
            _ => None,
        };
        match start {
            Some(start) => {
                self.starts.insert(name.clone(), start);
            }
            None => {
                self.starts.remove(name);
            }
        }
    }
}

fn whole_number(expr: &Expr) -> Option<i64> {
    match &expr.kind {
        ExprKind::Num { text } => text.parse().ok(),
        ExprKind::Neg { expr } => whole_number(expr).map(|v| -v),
        _ => None,
    }
}

impl Parser {
    fn enter(&mut self) -> Result<(), String> {
        self.depth += 1;
        if self.depth > 48 {
            return Err("expression nesting too deep".into());
        }
        Ok(())
    }
    fn leave(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }
    fn peek(&self) -> &Tok {
        self.toks.get(self.pos).unwrap_or(&Tok::Eof)
    }
    fn bump(&mut self) -> Tok {
        let t = self.peek().clone();
        if self.pos < self.toks.len() {
            self.pos += 1;
        }
        t
    }
    /// What follows the part that was read is an error: an expression is never cut short.
    fn expect_end(&self) -> Result<(), String> {
        match self.peek() {
            Tok::Eof => Ok(()),
            other => Err(format!("unexpected {other:?} after the expression")),
        }
    }
    fn expect_rparen(&mut self) -> Result<(), String> {
        if self.eat(&Tok::RParen) {
            Ok(())
        } else {
            Err(format!("expected `)`, found {:?}", self.peek()))
        }
    }
    fn eat(&mut self, expected: &Tok) -> bool {
        if self.peek() == expected {
            self.bump();
            true
        } else {
            false
        }
    }

    fn parse_statement(&mut self) -> Result<Statement, String> {
        let lhs = self.parse_expr()?;
        match self.peek() {
            Tok::Colon => {
                self.bump();
                let first = self.parse_expr()?;
                let rhs = if matches!(self.peek(), Tok::Comma) {
                    self.parse_value_table(&lhs, first)?
                } else {
                    unwrap_range_parens(first)
                };
                let target = expr_to_target(lhs)?;
                let tail = if self.eat(&Tok::Eq) {
                    let unit = self.parse_optional_unit()?;
                    Some(Tail::Eval { unit })
                } else if self.eat(&Tok::Esc(63)) {
                    let _ = self.parse_expr().ok();
                    Some(Tail::Sym {
                        keywords: Vec::<KeywordGroup>::new(),
                        number: None,
                    })
                } else {
                    None
                };
                Ok(Statement::synth(StatementKind::Define {
                    target,
                    rhs,
                    tail,
                }))
            }
            Tok::Tilde => {
                self.bump();
                let rhs = unwrap_range_parens(self.parse_expr()?);
                let target = expr_to_target(lhs)?;
                Ok(Statement::synth(StatementKind::GlobalDefine {
                    target,
                    rhs,
                }))
            }
            Tok::Eq => {
                self.bump();
                let unit = self.parse_optional_unit()?;
                Ok(Statement::synth(StatementKind::Evaluate {
                    expr: lhs,
                    unit,
                }))
            }
            Tok::Esc(63) => {
                self.bump();
                let _rhs = self.parse_expr().ok();
                Ok(Statement::synth(StatementKind::Symbolic {
                    expr: lhs,
                    keywords: Vec::<KeywordGroup>::new(),
                    number: None,
                }))
            }
            _ => Ok(Statement::synth(StatementKind::ExprRegion { expr: lhs })),
        }
    }

    /// `x[i := a, b, c`: a table of values, one for each value of the range `i`. The value for `i`
    /// is the element of the list at the distance of `i` from the first value of the range.
    fn parse_value_table(&mut self, target: &Expr, first: Expr) -> Result<Expr, String> {
        let mut cells = vec![first];
        while self.eat(&Tok::Comma) {
            cells.push(self.parse_expr()?);
        }
        let ExprKind::Index { indices, .. } = &target.kind else {
            return Err("a list of values needs an indexed name on its left".into());
        };
        let mut ranges = indices.iter().filter_map(|index| match &index.kind {
            ExprKind::Ident { name } => {
                let start = self.known.starts.get(name)?;
                Some((index, *start))
            }
            _ => None,
        });
        let (Some((index, start)), None) = (ranges.next(), ranges.next()) else {
            return Err(
                "a list of values needs one range with a known first value as index".into(),
            );
        };
        let shift = start - self.known.origin;
        let position = if shift == 0 {
            index.clone()
        } else {
            let op = if shift > 0 {
                BinaryOp::Sub
            } else {
                BinaryOp::Add
            };
            let distance = Expr::synth(ExprKind::Num {
                text: shift.abs().to_string(),
            });
            Expr::synth(ExprKind::binary(op, index.clone(), distance, false))
        };
        Ok(Expr::synth(ExprKind::Index {
            base: Box::new(Expr::synth(ExprKind::Matrix {
                rows: cells.len(),
                cols: 1,
                cells,
            })),
            indices: vec![position],
        }))
    }

    fn parse_optional_unit(&mut self) -> Result<Option<Expr>, String> {
        if self.eat(&Tok::Question) {
            if matches!(self.peek(), Tok::Ident(n) if n.as_simple() == Some("_n_u_l_l_")) {
                self.bump();
                return Ok(None);
            }
            if matches!(self.peek(), Tok::Eof) {
                return Ok(None);
            }
            return Ok(Some(self.parse_expr()?));
        }
        // `e=_n_u_l_l_`: nothing was written in the unit's place.
        if matches!(self.peek(), Tok::Ident(n) if n.as_simple() == Some("_n_u_l_l_")) {
            self.bump();
        }
        Ok(None)
    }

    fn parse_expr(&mut self) -> Result<Expr, String> {
        self.enter()?;
        let res = self.parse_program_seq();
        self.leave();
        res
    }

    /// Program line separator `{71}\x1b` (vertical bar `|`).
    fn parse_program_seq(&mut self) -> Result<Expr, String> {
        let first = self.parse_program_stmt()?;
        if !matches!(self.peek(), Tok::Esc(71)) {
            return Ok(first);
        }
        // The lines above are a group of their own: `((a | b) | c)`.
        let mut body = match first.kind {
            ExprKind::Program { body } => body,
            _ => vec![expr_to_program_stmt(first)],
        };
        while self.eat(&Tok::Esc(71)) {
            let otherwise = matches!(self.peek(), Tok::Esc(78));
            let next = self.parse_program_stmt()?;
            // `otherwise v` right after an `if` line is that line's `otherwise` branch.
            if otherwise {
                if let Some(Stmt {
                    kind:
                        StmtKind::If {
                            else_body: else_body @ None,
                            ..
                        },
                    ..
                }) = body.last_mut()
                {
                    *else_body = Some(expr_to_body(next));
                    continue;
                }
            }
            body.push(expr_to_program_stmt(next));
        }
        Ok(Expr::synth(ExprKind::Program { body }))
    }

    /// Program control operators: `{72}\x1b` (local assign), `{73}\x1b` (if), `{74}\x1b` (while), `{78}\x1b` (otherwise, before its value), `{79}\x1b` (for).
    fn parse_program_stmt(&mut self) -> Result<Expr, String> {
        if self.eat(&Tok::Esc(78)) {
            return self.parse_program_stmt();
        }
        let lhs = self.parse_range()?;
        match self.peek() {
            Tok::Esc(72) => {
                self.bump();
                let rhs = self.parse_program_stmt()?;
                let target = expr_to_target(lhs)?;
                Ok(Expr::synth(ExprKind::Program {
                    body: vec![Stmt::synth(StmtKind::LocalDef { target, rhs })],
                }))
            }
            Tok::Esc(73) => {
                self.bump();
                let cond = self.parse_program_stmt()?;
                let body = expr_to_body(lhs);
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
            Tok::Esc(79) => {
                self.bump();
                let header = self.parse_program_stmt()?;
                let body = expr_to_body(lhs);
                let (var, source) = extract_for_header(header);
                Ok(Expr::synth(ExprKind::Program {
                    body: vec![Stmt::synth(StmtKind::For { var, source, body })],
                }))
            }
            Tok::Esc(74) => {
                self.bump();
                let cond = self.parse_program_stmt()?;
                Ok(Expr::synth(ExprKind::Program {
                    body: vec![Stmt::synth(StmtKind::While {
                        cond,
                        body: expr_to_body(lhs),
                    })],
                }))
            }
            _ => Ok(lhs),
        }
    }

    /// Range: `a;b` or `a,b;c`.
    fn parse_range(&mut self) -> Result<Expr, String> {
        let first = self.parse_relational()?;
        if self.eat(&Tok::Semi) {
            let last = self.parse_relational()?;
            return Ok(Expr::synth(ExprKind::Range {
                first: Box::new(first),
                second: None,
                last: Box::new(last),
            }));
        }
        if matches!(self.peek(), Tok::Comma) {
            let save = self.pos;
            self.bump();
            if let Ok(second) = self.parse_relational() {
                if self.eat(&Tok::Semi) {
                    let last = self.parse_relational()?;
                    return Ok(Expr::synth(ExprKind::Range {
                        first: Box::new(first),
                        second: Some(Box::new(second)),
                        last: Box::new(last),
                    }));
                }
            }
            self.pos = save;
        }
        Ok(first)
    }

    fn parse_relational(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_additive()?;
        loop {
            let op = match self.peek() {
                Tok::BoolEq => BinaryOp::Eq,
                Tok::Esc(56) => BinaryOp::Ne,
                Tok::Lt => BinaryOp::Lt,
                Tok::Gt => BinaryOp::Gt,
                Tok::Le => BinaryOp::Le,
                Tok::Ge => BinaryOp::Ge,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_additive()?;
            lhs = Expr::synth(ExprKind::binary(op, lhs, rhs, false));
        }
        Ok(lhs)
    }

    fn parse_additive(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_multiplicative()?;
        loop {
            // `{54}\x1b` is the addition that continues on the next line.
            let (op, split) = match self.peek() {
                Tok::Plus => (BinaryOp::Add, false),
                Tok::Esc(54) => (BinaryOp::Add, true),
                Tok::Minus => (BinaryOp::Sub, false),
                _ => break,
            };
            self.bump();
            let rhs = self.parse_multiplicative()?;
            lhs = Expr::synth(ExprKind::binary(op, lhs, rhs, split));
        }
        Ok(lhs)
    }

    fn parse_multiplicative(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_quotient()?;
        loop {
            // `{53}\x1b` is a multiplication with a display style of its own.
            let op = match self.peek() {
                Tok::Star | Tok::Esc(53) => BinaryOp::Mul,
                Tok::Esc(50) => BinaryOp::Cross,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_quotient()?;
            lhs = Expr::synth(ExprKind::binary(op, lhs, rhs, false));
        }
        Ok(lhs)
    }

    /// A fraction binds tighter than a product: `a*b/c` is `a` times the fraction `b/c`.
    fn parse_quotient(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_unary()?;
        while self.eat(&Tok::Slash) {
            let rhs = self.parse_unary()?;
            lhs = Expr::synth(ExprKind::binary(BinaryOp::Div, lhs, rhs, false));
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> Result<Expr, String> {
        match self.peek() {
            Tok::Minus => {
                self.bump();
                let expr = self.parse_unary()?;
                Ok(Expr::synth(ExprKind::Neg {
                    expr: Box::new(expr),
                }))
            }
            Tok::Plus => {
                self.bump();
                self.parse_unary()
            }
            Tok::Backslash => {
                self.bump();
                let radicand = self.parse_power()?;
                Ok(Expr::synth(ExprKind::Root {
                    index: None,
                    radicand: Box::new(radicand),
                }))
            }
            Tok::Pipe => {
                self.bump();
                let expr = self.parse_power()?;
                Ok(Expr::synth(ExprKind::Abs {
                    expr: Box::new(expr),
                }))
            }
            Tok::Esc(55) => {
                // Vector sum `∑ v`
                self.bump();
                Ok(vector_sum(self.parse_power()?))
            }
            Tok::Esc(77) => {
                self.bump();
                Ok(Expr::synth(ExprKind::Program {
                    body: vec![Stmt::synth(StmtKind::Break)],
                }))
            }
            _ => self.parse_binder_or_power(),
        }
    }

    /// Range sum `i$body`, range prod `i#body`, 1st derivative `x"body`, or power. The body is the
    /// whole product that follows: `i$a*b/c` sums `a*b/c`.
    fn parse_binder_or_power(&mut self) -> Result<Expr, String> {
        let lhs = self.parse_power()?;
        match self.peek() {
            Tok::Dollar => {
                self.bump();
                let body = self.parse_multiplicative()?;
                let var = expr_to_ident(lhs);
                Ok(Expr::synth(ExprKind::Sum {
                    var,
                    index: None,
                    bounds: None,
                    body: Box::new(body),
                }))
            }
            Tok::Hash => {
                self.bump();
                let body = self.parse_multiplicative()?;
                let var = expr_to_ident(lhs);
                Ok(Expr::synth(ExprKind::Prod {
                    var,
                    index: None,
                    bounds: None,
                    body: Box::new(body),
                }))
            }
            Tok::Quote => {
                self.bump();
                let body = self.parse_multiplicative()?;
                let var = expr_to_ident(lhs);
                Ok(Expr::synth(ExprKind::Deriv {
                    var,
                    var_expr: None,
                    order: None,
                    body: Box::new(body),
                }))
            }
            _ => Ok(lhs),
        }
    }

    fn parse_power(&mut self) -> Result<Expr, String> {
        let mut base = self.parse_postfix()?;
        if self.eat(&Tok::Caret) {
            let exp = self.parse_unary()?;
            base = Expr::synth(ExprKind::Pow {
                left: Box::new(base),
                right: Box::new(exp),
            });
        }
        Ok(base)
    }

    /// Expressions separated by commas.
    fn parse_list(&mut self, out: &mut Vec<Expr>) -> Result<(), String> {
        out.push(self.parse_expr()?);
        while self.eat(&Tok::Comma) {
            out.push(self.parse_expr()?);
        }
        Ok(())
    }

    fn parse_postfix(&mut self) -> Result<Expr, String> {
        let mut expr = self.parse_primary()?;
        loop {
            match self.peek() {
                Tok::LParen => {
                    self.bump();
                    let mut args = Vec::new();
                    if !matches!(self.peek(), Tok::RParen) {
                        loop {
                            let arg = self.parse_expr()?;
                            args.push(Arg::Expr { expr: arg });
                            if !self.eat(&Tok::Comma) {
                                break;
                            }
                        }
                    }
                    if !self.eat(&Tok::RParen) {
                        return Err("expected `)` after call arguments".into());
                    }
                    expr = Expr::synth(ExprKind::Call {
                        callee: Box::new(expr),
                        args,
                    });
                }
                Tok::LBracket => {
                    self.bump();
                    let mut indices = Vec::new();
                    if self.eat(&Tok::LParen) {
                        // `a[((i,j))`: the list has parentheses of its own.
                        let start = self.pos;
                        let own = self.eat(&Tok::LParen);
                        self.parse_list(&mut indices)?;
                        if own && (indices.len() < 2 || !self.eat(&Tok::RParen)) {
                            indices.clear();
                            self.pos = start;
                            self.parse_list(&mut indices)?;
                        }
                        self.expect_rparen()?;
                    } else {
                        // Without parentheses the index is one name or number: `y[l-z[l` is a difference.
                        indices.push(self.parse_primary()?);
                    }
                    expr = Expr::synth(ExprKind::Index {
                        base: Box::new(expr),
                        indices,
                    });
                }
                Tok::Bang => {
                    self.bump();
                    expr = Expr::synth(ExprKind::Factorial {
                        expr: Box::new(expr),
                    });
                }
                Tok::Percent => {
                    self.bump();
                    expr = Expr::synth(ExprKind::Percent {
                        expr: Box::new(expr),
                    });
                }
                Tok::Esc(51) => {
                    self.bump();
                    expr = Expr::synth(ExprKind::Transpose {
                        expr: Box::new(expr),
                    });
                }
                Tok::Esc(49) => {
                    self.bump();
                    expr = Expr::synth(ExprKind::Vectorize {
                        expr: Box::new(expr),
                    });
                }
                Tok::Esc(52) => {
                    self.bump();
                    let index = self.parse_primary()?;
                    expr = Expr::synth(ExprKind::Column {
                        base: Box::new(expr),
                        index: Box::new(index),
                    });
                }
                Tok::RBracket => {
                    self.bump();
                    expr = Expr::synth(ExprKind::Conj {
                        expr: Box::new(expr),
                    });
                }
                _ => break,
            }
        }
        Ok(expr)
    }

    fn parse_primary(&mut self) -> Result<Expr, String> {
        match self.bump() {
            Tok::Num(text) => Ok(Expr::synth(ExprKind::Num { text })),
            Tok::Imag(text, symbol) => Ok(Expr::synth(ExprKind::Imag { text, symbol })),
            Tok::Ident(name) => Ok(Expr::synth(ExprKind::Ident { name })),
            Tok::LParen => self.parse_paren_group(),
            other => Err(format!("unexpected token {other:?}")),
        }
    }

    fn parse_paren_group(&mut self) -> Result<Expr, String> {
        // Matrix: `({rows,cols}\xf6e1\xf6e2...)`
        if let Tok::MatrixHead(rows, cols) = self.peek().clone() {
            self.bump();
            let mut cells = Vec::with_capacity(rows * cols);
            while self.eat(&Tok::MatrixSep) {
                cells.push(self.parse_expr()?);
            }
            self.expect_rparen()?;
            // The cells are written in the reverse of column-major order.
            cells.reverse();
            let mut row_major = Vec::with_capacity(rows * cols);
            for r in 0..rows {
                for c in 0..cols {
                    let idx = c * rows + r;
                    row_major.push(
                        cells
                            .get(idx)
                            .cloned()
                            .unwrap_or_else(|| Expr::synth(ExprKind::Num { text: "0".into() })),
                    );
                }
            }
            return Ok(Expr::synth(ExprKind::Matrix {
                rows,
                cols,
                cells: row_major,
            }));
        }

        let first = self.parse_expr()?;

        // Definite integral: `(lo&hi`body&var)`
        if self.eat(&Tok::Amp) {
            let hi = self.parse_expr()?;
            if self.eat(&Tok::Backtick) {
                let body = self.parse_expr()?;
                self.eat(&Tok::Amp);
                let var_expr = self.parse_expr()?;
                self.expect_rparen()?;
                return Ok(Expr::synth(ExprKind::Integral {
                    var: expr_to_ident(var_expr),
                    bounds: Some(Bounds {
                        lo: Box::new(first),
                        hi: Box::new(hi),
                        glyph: BoundGlyph::In,
                    }),
                    domain: None,
                    algorithm: None,
                    body: Box::new(body),
                }));
            }
            self.expect_rparen()?;
            return Ok(first);
        }

        // Tuple-postfix calculus constructs:
        if matches!(self.peek(), Tok::Comma) {
            let mut items = vec![first];
            while self.eat(&Tok::Comma) {
                items.push(self.parse_expr()?);
            }
            self.expect_rparen()?;
            match self.peek() {
                Tok::Esc(62) if items.len() == 3 => {
                    self.bump();
                    let body = items.pop().unwrap();
                    let var = expr_to_ident(items.pop().unwrap());
                    let order = items.pop().unwrap();
                    return Ok(Expr::synth(ExprKind::Deriv {
                        var,
                        var_expr: None,
                        order: Some(Box::new(order)),
                        body: Box::new(body),
                    }));
                }
                Tok::Esc(64) if items.len() == 4 => {
                    self.bump();
                    let body = items.pop().unwrap();
                    let var = expr_to_ident(items.pop().unwrap());
                    let hi = items.pop().unwrap();
                    let lo = items.pop().unwrap();
                    return Ok(Expr::synth(ExprKind::Sum {
                        var,
                        index: None,
                        bounds: Some(Bounds {
                            lo: Box::new(lo),
                            hi: Box::new(hi),
                            glyph: BoundGlyph::In,
                        }),
                        body: Box::new(body),
                    }));
                }
                Tok::Esc(65) if items.len() == 4 => {
                    self.bump();
                    let body = items.pop().unwrap();
                    let var = expr_to_ident(items.pop().unwrap());
                    let hi = items.pop().unwrap();
                    let lo = items.pop().unwrap();
                    return Ok(Expr::synth(ExprKind::Prod {
                        var,
                        index: None,
                        bounds: Some(Bounds {
                            lo: Box::new(lo),
                            hi: Box::new(hi),
                            glyph: BoundGlyph::In,
                        }),
                        body: Box::new(body),
                    }));
                }
                Tok::Esc(67) if items.len() == 2 => {
                    self.bump();
                    let body = items.pop().unwrap();
                    let var = expr_to_ident(items.pop().unwrap());
                    return Ok(Expr::synth(ExprKind::Integral {
                        var,
                        bounds: None,
                        domain: None,
                        algorithm: None,
                        body: Box::new(body),
                    }));
                }
                Tok::Esc(68) if items.len() == 3 => {
                    self.bump();
                    let body = items.pop().unwrap();
                    let var = expr_to_ident(items.pop().unwrap());
                    let target = items.pop().unwrap();
                    return Ok(Expr::synth(ExprKind::Limit {
                        var,
                        target: Box::new(target),
                        side: LimitSide::Both,
                        body: Box::new(body),
                    }));
                }
                other => {
                    return Err(format!(
                        "a list of {} expressions before {other:?}",
                        items.len()
                    ))
                }
            }
        }

        self.expect_rparen()?;
        // Text `.mcd` wraps almost every sub-expression in grouping parentheses;
        // returning the inner expression avoids redundant nested `Paren` nodes, and
        // normalization adds back the ones the grouping needs.
        Ok(first)
    }
}

pub(super) fn unwrap_range_parens(expr: Expr) -> Expr {
    if matches!(strip_parens_ref(&expr).kind, ExprKind::Range { .. }) {
        strip_parens(expr)
    } else {
        expr
    }
}

fn strip_parens_ref(mut expr: &Expr) -> &Expr {
    while let ExprKind::Paren { expr: inner } = &expr.kind {
        expr = inner;
    }
    expr
}

pub(super) fn strip_parens(mut expr: Expr) -> Expr {
    while let ExprKind::Paren { expr: inner } = expr.kind {
        expr = *inner;
    }
    expr
}

pub(super) fn expr_to_ident(expr: Expr) -> Ident {
    match strip_parens(expr).kind {
        ExprKind::Ident { name } => Ident::new(name),
        _ => Ident::new(Name::plain("_")),
    }
}

pub(super) fn expr_to_target(expr: Expr) -> Result<Target, String> {
    match strip_parens(expr).kind {
        ExprKind::Ident { name } => Ok(Target::synth(TargetKind::Ident { name })),
        ExprKind::Call { callee, args } => {
            let name = expr_to_ident(*callee);
            let params = args
                .into_iter()
                .map(|a| match a {
                    Arg::Expr { expr: e } => Param::from(expr_to_ident(e)),
                    Arg::InlineDef { target, .. } => match target.kind {
                        TargetKind::Ident { name } => Param::new(name),
                        _ => Param::new(Name::plain("_")),
                    },
                })
                .collect();
            Ok(Target::synth(TargetKind::FunctionHead { name, params }))
        }
        ExprKind::Index { base, indices } => {
            let base = Box::new(expr_to_target(*base)?);
            Ok(Target::synth(TargetKind::Index { base, indices }))
        }
        ExprKind::Column { base, index } => {
            let base = Box::new(expr_to_target(*base)?);
            Ok(Target::synth(TargetKind::Column { base, index }))
        }
        ExprKind::Matrix { rows, cols, cells } => {
            let targets = cells
                .into_iter()
                .map(expr_to_target)
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Target::synth(TargetKind::Destructure {
                rows,
                cols,
                cells: targets,
            }))
        }
        other => Ok(Target::synth(TargetKind::Invalid {
            expr: Box::new(Expr::synth(other)),
        })),
    }
}

pub(super) fn expr_to_program_stmt(expr: Expr) -> Stmt {
    match strip_parens(expr) {
        Expr {
            kind: ExprKind::Program { mut body },
            ..
        } if body.len() == 1 => body.remove(0),
        other => Stmt::synth(StmtKind::ExprStmt { expr: other }),
    }
}

pub(super) fn expr_to_body(expr: Expr) -> Vec<Stmt> {
    match strip_parens(expr) {
        Expr {
            kind: ExprKind::Program { body },
            ..
        } => body,
        other => vec![Stmt::synth(StmtKind::ExprStmt { expr: other })],
    }
}

pub(super) fn extract_for_header(header: Expr) -> (Ident, Expr) {
    match strip_parens(header) {
        Expr {
            kind: ExprKind::Program { mut body },
            ..
        } if body.len() == 1 => {
            if let StmtKind::LocalDef { target, rhs } = body.remove(0).kind {
                let var = match target.kind {
                    TargetKind::Ident { name } => Ident::new(name),
                    _ => Ident::new(Name::plain("i")),
                };
                return (var, unwrap_range_parens(rhs));
            }
            (
                Ident::new(Name::plain("i")),
                Expr::synth(ExprKind::Num { text: "0".into() }),
            )
        }
        other => (Ident::new(Name::plain("i")), unwrap_range_parens(other)),
    }
}

/// The body of the `{…}` group that starts right before `at` (the position of its first control
/// word), without its braces.
fn rtf_group(rtf: &str, at: usize) -> &str {
    let mut depth = 1usize;
    for (k, c) in rtf[at..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return &rtf[at..at + k];
                }
            }
            _ => {}
        }
    }
    &rtf[at..]
}

/// The entries `\<word>N … name;` of an RTF table (`fonttbl`, `stylesheet`): number to name.
fn rtf_table(rtf: &str, table: &str, word: char) -> std::collections::HashMap<i32, String> {
    let mut entries = std::collections::HashMap::new();
    let Some(start) = rtf.find(&format!("\\{table}")) else {
        return entries;
    };
    let body = rtf_group(rtf, start + table.len() + 1);
    for entry in body.split(';') {
        let mut number = None;
        let mut name = String::new();
        let chars: Vec<char> = entry.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            match chars[i] {
                '\\' => {
                    let mut j = i + 1;
                    while j < chars.len() && chars[j].is_ascii_alphabetic() {
                        j += 1;
                    }
                    let control: String = chars[i + 1..j].iter().collect();
                    let mut digits = String::new();
                    while j < chars.len() && (chars[j].is_ascii_digit() || chars[j] == '-') {
                        digits.push(chars[j]);
                        j += 1;
                    }
                    if control.len() == 1 && control.starts_with(word) && number.is_none() {
                        number = digits.parse().ok();
                    }
                    if j < chars.len() && chars[j] == ' ' {
                        j += 1;
                    }
                    i = j.max(i + 1);
                }
                '{' | '}' => i += 1,
                c => {
                    name.push(c);
                    i += 1;
                }
            }
        }
        if let Some(n) = number {
            entries.insert(n, name.trim().to_owned());
        }
    }
    entries
}

/// The rich text of a `.TXT` region's RTF document: what it writes on the text is imported as it
/// is. Paragraphs, bold, italic, underline, the size in half points, the alignment, a named
/// style that is one of ours, and the Symbol font.
pub(super) fn rtf_rich_text(rtf: &str) -> RichText {
    #[derive(Debug, Clone, Default)]
    struct Chars {
        bold: bool,
        italic: bool,
        underline: bool,
        half_points: Option<u32>,
        symbol: bool,
        skip: bool,
    }
    let fonts = rtf_table(rtf, "fonttbl", 'f');
    let styles = rtf_table(rtf, "stylesheet", 's');
    let chars: Vec<char> = rtf.chars().collect();
    let mut stack: Vec<Chars> = vec![Chars::default()];
    let mut paragraphs: Vec<Paragraph> = Vec::new();
    let mut paragraph = Paragraph::default();
    let mut piece = String::new();
    let mut piece_fmt: Option<Chars> = None;
    let mut skip_after_unicode = 0usize;

    fn flush(paragraph: &mut Paragraph, piece: &mut String, fmt: &Option<Chars>) {
        if piece.is_empty() {
            return;
        }
        let fmt = fmt.clone().unwrap_or_default();
        paragraph.runs.push(Run::Text(TextRun {
            text: std::mem::take(piece),
            bold: fmt.bold,
            italic: fmt.italic,
            underline: fmt.underline,
            size: fmt
                .half_points
                .map(|h| f64::from(h) / 2.0)
                .filter(|pt| (pt - 10.0).abs() > 0.01 && *pt > 0.0),
            ..TextRun::default()
        }));
    }
    let push_char = |c: char,
                     state: &Chars,
                     paragraph: &mut Paragraph,
                     piece: &mut String,
                     piece_fmt: &mut Option<Chars>| {
        let c = if state.symbol && (c as u32) < 0x100 {
            super::mcd_binary::symbol_char(c as u8)
        } else {
            c
        };
        let same = piece_fmt.as_ref().is_some_and(|f| {
            f.bold == state.bold
                && f.italic == state.italic
                && f.underline == state.underline
                && f.half_points == state.half_points
        });
        if !same {
            flush(paragraph, piece, piece_fmt);
            *piece_fmt = Some(state.clone());
        }
        piece.push(c);
    };

    let mut i = 0;
    while i < chars.len() {
        let skipping = stack.last().is_some_and(|s| s.skip);
        match chars[i] {
            '{' => {
                let top = stack.last().cloned().unwrap_or_default();
                stack.push(top);
                i += 1;
            }
            '}' => {
                stack.pop();
                if stack.is_empty() {
                    stack.push(Chars::default());
                }
                i += 1;
            }
            '\\' => {
                let Some(&next) = chars.get(i + 1) else {
                    break;
                };
                if next == '\'' {
                    let hex: String = chars.iter().skip(i + 2).take(2).collect();
                    if let Ok(byte) = u8::from_str_radix(&hex, 16) {
                        if !skipping && skip_after_unicode == 0 {
                            let state = stack.last().cloned().unwrap_or_default();
                            let c = if state.symbol {
                                byte as char
                            } else {
                                windows_1252(byte)
                            };
                            push_char(c, &state, &mut paragraph, &mut piece, &mut piece_fmt);
                        }
                        skip_after_unicode = skip_after_unicode.saturating_sub(1);
                    }
                    i += 4;
                    continue;
                }
                if !next.is_ascii_alphabetic() {
                    if next == '*' {
                        if let Some(top) = stack.last_mut() {
                            top.skip = true;
                        }
                    } else if matches!(next, '{' | '}' | '\\') && !skipping {
                        let state = stack.last().cloned().unwrap_or_default();
                        push_char(next, &state, &mut paragraph, &mut piece, &mut piece_fmt);
                    }
                    i += 2;
                    continue;
                }
                let mut j = i + 1;
                while j < chars.len() && chars[j].is_ascii_alphabetic() {
                    j += 1;
                }
                let word: String = chars[i + 1..j].iter().collect();
                let mut number = String::new();
                if j < chars.len() && (chars[j] == '-' || chars[j].is_ascii_digit()) {
                    number.push(chars[j]);
                    j += 1;
                    while j < chars.len() && chars[j].is_ascii_digit() {
                        number.push(chars[j]);
                        j += 1;
                    }
                }
                if j < chars.len() && chars[j] == ' ' {
                    j += 1;
                }
                let value: Option<i32> = number.parse().ok();
                let on = value != Some(0);
                if let Some(top) = stack.last_mut() {
                    match word.as_str() {
                        "fonttbl" | "colortbl" | "stylesheet" | "info" | "pict" => top.skip = true,
                        _ if top.skip => {}
                        "plain" => {
                            let skip = top.skip;
                            *top = Chars {
                                skip,
                                ..Chars::default()
                            };
                        }
                        "b" => top.bold = on,
                        "i" => top.italic = on,
                        "ul" => top.underline = on,
                        "ulnone" => top.underline = false,
                        "fs" => top.half_points = value.and_then(|v| u32::try_from(v).ok()),
                        "f" => {
                            top.symbol = value
                                .and_then(|v| fonts.get(&v))
                                .is_some_and(|name| name.eq_ignore_ascii_case("Symbol"))
                        }
                        "pard" => {
                            paragraph.style = ParagraphStyle::Normal;
                            paragraph.align = ParagraphAlign::Left;
                        }
                        "ql" => paragraph.align = ParagraphAlign::Left,
                        "qc" => paragraph.align = ParagraphAlign::Center,
                        "qr" => paragraph.align = ParagraphAlign::Right,
                        "qj" => paragraph.align = ParagraphAlign::Justify,
                        "s" => {
                            paragraph.style = match value
                                .and_then(|v| styles.get(&v))
                                .map(|n| n.to_ascii_lowercase())
                                .as_deref()
                            {
                                Some("heading 1") => ParagraphStyle::Heading1,
                                Some("heading 2") => ParagraphStyle::Heading2,
                                Some("heading 3") => ParagraphStyle::Heading3,
                                Some("title") => ParagraphStyle::Title,
                                Some("subtitle") => ParagraphStyle::Subtitle,
                                _ => ParagraphStyle::Normal,
                            }
                        }
                        "par" => {
                            flush(&mut paragraph, &mut piece, &piece_fmt);
                            piece_fmt = None;
                            let next = Paragraph {
                                style: paragraph.style,
                                align: paragraph.align,
                                runs: Vec::new(),
                            };
                            paragraphs.push(std::mem::replace(&mut paragraph, next));
                        }
                        "line" | "tab" => {
                            let state = top.clone();
                            push_char(' ', &state, &mut paragraph, &mut piece, &mut piece_fmt);
                        }
                        "u" => {
                            if let Some(code) = value {
                                let code = if code < 0 { code + 65536 } else { code };
                                if let Some(ch) = char::from_u32(code as u32) {
                                    let state = top.clone();
                                    push_char(
                                        ch,
                                        &state,
                                        &mut paragraph,
                                        &mut piece,
                                        &mut piece_fmt,
                                    );
                                }
                                skip_after_unicode = 1;
                            }
                        }
                        _ => {}
                    }
                }
                i = j;
            }
            '\r' | '\n' => i += 1,
            c => {
                if !skipping {
                    if skip_after_unicode > 0 {
                        skip_after_unicode -= 1;
                    } else {
                        let state = stack.last().cloned().unwrap_or_default();
                        push_char(c, &state, &mut paragraph, &mut piece, &mut piece_fmt);
                    }
                }
                i += 1;
            }
        }
    }
    flush(&mut paragraph, &mut piece, &piece_fmt);
    if !paragraph.runs.is_empty() || paragraphs.is_empty() {
        paragraphs.push(paragraph);
    }
    let mut rich = RichText(paragraphs);
    rich.normalize();
    rich
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_text_binary_and_encrypted_mcd_headers() {
        assert_eq!(
            detect_mcd_format(b".MCAD 304020000 1 76\r\n"),
            McdFormat::Text
        );
        assert_eq!(detect_mcd_format(b".MCD 25000 60\r\n"), McdFormat::Text);
        assert_eq!(
            detect_mcd_format(b".MCAD 308000000\x0c\x00\x00"),
            McdFormat::Binary
        );
        assert_eq!(
            detect_mcd_format(b".MCAD 310000000\x0c\x00\x00"),
            McdFormat::Binary
        );
        assert_eq!(
            detect_mcd_format(b".MCAD 311000000\xa5\xb3\x00"),
            McdFormat::Encrypted
        );
        assert_eq!(
            detect_mcd_format(b".MCAD 310050000\x34\x00"),
            McdFormat::Encrypted
        );
        assert_eq!(
            detect_mcd_format(b".MCDCOMPRESSION\x97Sht"),
            McdFormat::Encrypted
        );
    }

    #[test]
    fn encrypted_mcd_returns_clear_conversion_message() {
        let err = import_mcd_bytes(b".MCAD 311000000\xa5\xb3\x00", "secret.mcd").unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("encrypted"), "{msg}");
        assert!(msg.contains(".xmcd"), "{msg}");
    }

    #[test]
    fn imports_basic_text_mcd_with_text_math_matrix_and_plot() {
        let sample = concat!(
            ".MCAD 304020000 1 76\r\n",
            ".CMD SET ORIGIN 0\r\n",
            ".CMD FORMAT pr=4\r\n",
            ".TXT 3 2 10 0 0\r\n",
            "Cg a72.000000,72.000000,40\r\n",
            "{\\rtf1\\ansi \\plain Hello optics}\r\n",
            ".EQN 4 0 11 0 0\r\n",
            "{0:\\q.i}NAME:0.5\x11\r\n",
            ".EQN 4 0 12 0 0\r\n",
            "{0:v}NAME:({2,1}\u{00f6}1\u{00f6}2)\x11\r\n",
            ".EQN 4 0 13 0 0\r\n",
            "{0:\\q.i}NAME={0}?deg\x11\r\n",
            ".EQN 4 0 14 0 0\r\n",
            "1&0&sin(x)@10&0&x\x11\r\n",
        );
        let imported = import_mcd_bytes(sample.as_bytes(), "sample.mcd").unwrap();
        assert!(imported.text.contains("Hello optics"), "{}", imported.text);
        assert!(imported.text.contains("θ"), "{}", imported.text);
        assert!(imported.text.contains("plot:"), "{}", imported.text);
    }

    #[test]
    fn imports_what_the_rtf_writes_on_a_text() {
        let sample = concat!(
            ".MCAD 304020000 1 76\r\n",
            ".TXT 3 2 10 0 0\r\n",
            "Cg a72.000000,72.000000,40\r\n",
            "{\\rtf\\ansi \\deff0{\\colortbl;\\red0\\green0\\blue128;}{\\fonttbl{\\f0\\fcharset0\\fnil Arial;}",
            "{\\f1\\fnil Symbol;}}{\\stylesheet{\\s1 Heading 1;}{\\s2 Note;}}\\plain\\cf1\\fs20 ",
            "\\pard\\qc {\\b\\fs28 Filters} for {\\i the} plant\\par ",
            "\\pard {\\f1 g}=0, {\\ul under}\\par ",
            "\\pard\\s1 Results\\par ",
            "\\pard\\s2\\fs20 A note}\r\n",
        );
        let imported = import_mcd_bytes(sample.as_bytes(), "rtf.mcd").unwrap();
        let text = &imported.text;
        assert!(
            text.contains("{align=center}{size=14}**Filters**{size} for *the* plant"),
            "{text}"
        );
        assert!(text.contains("γ=0, ++under++"), "{text}");
        assert!(text.contains("{style=heading1}Results"), "{text}");
        // A style we do not have is Normal, its definition not copied.
        assert!(text.contains("\n\n        A note"), "{text}");
        // The default dark blue colour is not imported.
        assert!(!text.contains("{color="), "{text}");
    }

    #[test]
    fn keeps_the_grouping_of_a_parenthesised_sum_in_a_product() {
        let sample = concat!(
            ".MCAD 304020000 1 76
",
            ".EQN 4 0 11 0 0
",
            "{0:x}NAME:({0:a}NAME+{0:b}NAME)*{0:c}NAME
",
        );
        let imported = import_mcd_bytes(sample.as_bytes(), "grouping.mcd").unwrap();
        assert!(
            imported.text.contains("x := (a + b)·c"),
            "{}",
            imported.text
        );
    }

    /// The formulas of a text file made of `equations`, as the worksheet writes them.
    fn maths(header: &str, equations: &[&str]) -> Vec<String> {
        let mut bytes = format!("{header}\r\n").into_bytes();
        for equation in equations {
            bytes.extend_from_slice(b".EQN 4 0 0 0 0\r\n");
            bytes.extend(equation.chars().map(|c| c as u8));
            bytes.extend_from_slice(b"\x11\r\n");
        }
        let imported = import_mcd_bytes(&bytes, "sample.mcd").unwrap();
        assert!(
            imported
                .report
                .issues
                .iter()
                .all(|issue| !issue.code.ends_with("unsupported")),
            "{:?}",
            imported.report.issues
        );
        let id = DocumentId::new("sample.eqv").unwrap();
        let parsed = crate::worksheet_file::parse_document(id, &imported.text).unwrap();
        let regions = parsed.document.regions.iter();
        regions
            .filter_map(|region| match region.as_ref() {
                DocumentRegion::Math(math) => Some(print_statement(&math.statement)),
                _ => None,
            })
            .collect()
    }

    const TEXT: &str = ".MCAD 304020000 1 76";

    #[test]
    fn reads_the_cells_of_a_matrix_from_the_last() {
        let read = maths(
            TEXT,
            &[
                "{0:v}NAME:({3,1}\u{f6}3\u{f6}2\u{f6}1)",
                "{0:A}NAME:({2,2}\u{f6}4\u{f6}2\u{f6}3\u{f6}1)",
                "{0:z}NAME:({2,1}\u{f6}0.5-0.25i\u{f6}2i)",
            ],
        );
        assert_eq!(
            read,
            [
                "v := [1; 2; 3]",
                "A := [1, 2; 3, 4]",
                "z := [2i; 0.5 - 0.25i]"
            ]
        );
    }

    #[test]
    fn a_fraction_binds_tighter_than_the_product_before_it() {
        let read = maths(
            TEXT,
            &[
                "{0:y}NAME:{0:a}NAME*{0:b}NAME/{0:c}NAME",
                "{0:y}NAME:({0:i}NAME${0:a}NAME*{0:b}NAME)+1",
                "{0:y}NAME:{0:a}NAME{54}\u{1b}-{0:b}NAME",
                "{0:y}NAME:{0:a}NAME{53}\u{1b}{0:b}NAME",
            ],
        );
        assert_eq!(read[0], "y := a·b/c");
        assert_eq!(read[1], "y := ∑[i] a·b + 1");
        assert!(
            read[2].contains('+') && read[2].contains("-b"),
            "{}",
            read[2]
        );
        assert_eq!(read[3], "y := a·b");
    }

    #[test]
    fn reads_the_conjugate_the_vector_sum_and_the_empty_unit() {
        let read = maths(
            TEXT,
            &[
                "{0:y}NAME:({0:a}NAME)]*{0:b}NAME",
                "{0:y}NAME:{55}\u{1b}({0:v}NAME)",
                "{0:M}NAME=_n_u_l_l_",
                "{0:y}NAME:({0:Kx}NAME)[(({0:i}NAME,{0:j}NAME))",
                "{0:\\j}NAME:{0:\\f}NAME+{0:L'}NAME",
            ],
        );
        assert_eq!(
            read,
            [
                "y := \\conj(a)·b",
                "y := vsum(v)",
                "M =",
                "y := Kx[i, j]",
                "ϕ := φ + L'"
            ]
        );
    }

    #[test]
    fn reads_the_lines_of_a_program() {
        let read = maths(
            TEXT,
            &[
                "{0:f}NAME({0:x}NAME):((({0:y}NAME{72}\u{1b}0){71}\u{1b}({0:y}NAME{72}\u{1b}1){73}\u{1b}({0:x}NAME>0)){71}\u{1b}{78}\u{1b}({0:y}NAME{72}\u{1b}2)){71}\u{1b}{0:y}NAME",
                "{0:g}NAME({0:x}NAME):(({0:x}NAME{72}\u{1b}{0:x}NAME\u{2d}1){74}\u{1b}({0:x}NAME>0)){71}\u{1b}{0:x}NAME",
            ],
        );
        assert_eq!(
            read[0],
            "f(x) := program\n  y ← 0\n  if x > 0\n    y ← 1\n  else\n    y ← 2\n  y"
        );
        assert_eq!(
            read[1],
            "g(x) := program\n  while x > 0\n    x ← x - 1\n  x"
        );
    }

    #[test]
    fn a_list_of_values_gives_one_to_each_value_of_the_range() {
        let read = maths(
            TEXT,
            &[
                "{0:i}NAME:0;2",
                "({0:x}NAME)[({0:i}NAME):5,7,9",
                "{0:k}NAME:1;3",
                "({0:y}NAME)[({0:k}NAME):5,7,9",
            ],
        );
        assert_eq!(read[1], "x[i] := [5; 7; 9][i]");
        assert_eq!(read[3], "y[k] := [5; 7; 9][k - 1]");
    }

    #[test]
    fn writes_out_the_units_and_keeps_the_indexed_definitions() {
        let read = maths(
            TEXT,
            &[
                "{0:F}NAME:2*{0:kg}NAME*{0:g}NAME",
                "{0:L}NAME:3",
                "{0:V}NAME:{0:L}NAME*{0:m}NAME",
                "{0:k}NAME:0;4",
                "({0:d}NAME)[({0:k}NAME+1):({0:d}NAME)[({0:k}NAME)*2",
            ],
        );
        assert_eq!(read[0], "F := 2·kg@unit·g@const");
        assert_eq!(read[2], "V := L·m@unit");
        // The definition repeats by itself: it is kept as it is written.
        assert_eq!(read[4], "d[k + 1] := d[k]·2");
    }

    #[test]
    fn reads_the_greek_letters_of_a_dos_file() {
        // `ã` is π and `å` is σ in the code page of the file; `ó` is still ≤.
        let read = maths(
            ".MCD 25000 0",
            &["\u{e5}:2*\u{e3}", "{0:y}NAME:{0:if}NAME(\u{e5}\u{f3}1,0,1)"],
        );
        assert_eq!(read, ["σ := 2·π", "y := if(σ ≤ 1, 0, 1)"]);
    }

    #[test]
    fn reports_what_it_does_not_understand_whole() {
        let sample = concat!(
            ".MCAD 304020000 1 76\r\n",
            ".ATT\r\n.LINK other.mcd\r\n.ATT_END\r\n",
            ".EQN 4 0 11 0 0\r\n({0:x}NAME,{0:y}NAME)\x11\r\n",
            ".EQN 4 0 12 0 0\r\n{0:a}NAME:1 )\x11\r\n",
        );
        let imported = import_mcd_bytes(sample.as_bytes(), "sample.mcd").unwrap();
        let codes: Vec<&str> = imported
            .report
            .issues
            .iter()
            .map(|i| i.code.as_str())
            .collect();
        assert_eq!(
            codes,
            ["link-not-imported", "math-unsupported", "math-unsupported"]
        );
        assert_eq!(imported.report.regions_imported, 0);
    }

    #[test]
    fn an_encrypted_file_is_refused_whatever_follows_its_version() {
        for version in ["310050000", "311000000", "312000000"] {
            let file = format!(".MCAD {version} abc");
            assert_eq!(detect_mcd_format(file.as_bytes()), McdFormat::Encrypted);
        }
    }
}
