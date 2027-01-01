//! `.xmcd` import: golden tests on synthetic worksheets. The
//! corpus measurement is `xmcd_corpus.rs`.
//!
//! A fixture is `fixtures/xmcd/<name>.xmcd`; the golden worksheet is `<name>.expected.eqv` and the
//! golden report `<name>.report.expected.txt`. `EQUAVELA_UPDATE_GOLDEN=1` rewrites them.

use equavela_core::mcdx::{import_xmcd_bytes, ImportError, Imported};
use std::path::{Path, PathBuf};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/xmcd")
}

fn import(name: &str) -> Imported {
    let bytes = std::fs::read(fixtures().join(format!("{name}.xmcd"))).unwrap();
    import_xmcd_bytes(&bytes, &format!("{name}.xmcd")).expect("the fixture imports")
}

fn check_golden(path: PathBuf, actual: &str) {
    if std::env::var("EQUAVELA_UPDATE_GOLDEN").is_ok() || !path.exists() {
        std::fs::write(&path, actual).unwrap();
    }
    let expected = std::fs::read_to_string(&path)
        .unwrap()
        .replace("\r\n", "\n");
    assert_eq!(actual, expected, "golden {}", path.display());
}

fn report_text(imported: &Imported) -> String {
    let r = &imported.report;
    let mut out = format!(
        "regions {} of {}, page breaks {}\n",
        r.regions_imported, r.regions_total, r.page_breaks
    );
    for issue in &r.issues {
        out.push_str(&format!(
            "issue {} {} {}\n",
            issue.code,
            issue.region.as_deref().unwrap_or("-"),
            issue.message
        ));
    }
    for note in &r.notes {
        out.push_str(&format!(
            "note {} {} {}\n",
            note.code,
            note.region.as_deref().unwrap_or("-"),
            note.message
        ));
    }
    out
}

/// One worksheet with page, header and footer, settings, text, math with the `.xmcd`
/// forms, implicit units, pictures, a page break, an area, and the reported kinds.
#[test]
fn basic_worksheet_matches_the_golden_worksheet() {
    let imported = import("basic");
    check_golden(fixtures().join("basic.expected.eqv"), &imported.text);
    check_golden(
        fixtures().join("basic.report.expected.txt"),
        &report_text(&imported),
    );
    let id = equavela_core::project::DocumentId::new("/t.eqv").unwrap();
    equavela_core::worksheet_file::parse_document(id, &imported.text)
        .expect("the imported worksheet reads back");
}

/// a file that is not an `.xmcd` worksheet is refused with the reason.
#[test]
fn other_xml_is_refused() {
    let error = import_xmcd_bytes(b"<html/>", "page.xmcd").unwrap_err();
    assert!(matches!(error, ImportError::NotXmcd { .. }), "{error}");
    let error = import_xmcd_bytes(b"<worksheet", "broken.xmcd").unwrap_err();
    assert!(matches!(error, ImportError::Xml { .. }), "{error}");
}

/// A hyperlink region is reported and left out: its target never reaches the worksheet.
#[test]
fn a_hyperlink_is_reported_and_its_target_is_not_imported() {
    let sheet = concat!(
        "<worksheet xmlns=\"http://schemas.mathsoft.com/worksheet30\"><regions>",
        "<region region-id=\"1\" left=\"0\" top=\"0\" width=\"80\" height=\"20\">",
        "<link href=\"javascript:alert(1)\"/></region>",
        "</regions></worksheet>"
    );
    let imported = import_xmcd_bytes(sheet.as_bytes(), "link.xmcd").unwrap();
    let issue = imported
        .report
        .issues
        .iter()
        .find(|issue| issue.code == "link-not-imported")
        .expect("the hyperlink is reported");
    assert!(
        issue.message.contains("javascript:alert(1)"),
        "{}",
        issue.message
    );
    assert!(!imported.text.contains("javascript"), "{}", imported.text);
}

/// plots made for the purpose with the reference application, one setting changed per
/// plot (limits, traces, pairing, log scale, grid, crossed axes, line style, colour, points,
/// bars, stems, symbol, labels and title, legend label and visibility, column, call, root).
#[test]
fn plots_match_the_golden_worksheet() {
    let imported = import("plots");
    check_golden(fixtures().join("plots.expected.eqv"), &imported.text);
    check_golden(
        fixtures().join("plots.report.expected.txt"),
        &report_text(&imported),
    );
    let id = equavela_core::project::DocumentId::new("/t.eqv").unwrap();
    equavela_core::worksheet_file::parse_document(id, &imported.text)
        .expect("the imported worksheet reads back");
}

/// two consecutive traces of the error type become one error trace whose y is the matrix of
/// the bar ends, with a range variable too; a pair with different x expressions and a trace
/// with no partner stay lines, each with a note.
#[test]
fn error_pairs_match_the_golden_worksheet() {
    let imported = import("error_bars");
    check_golden(fixtures().join("error_bars.expected.eqv"), &imported.text);
    check_golden(
        fixtures().join("error_bars.report.expected.txt"),
        &report_text(&imported),
    );
    let id = equavela_core::project::DocumentId::new("/t.eqv").unwrap();
    equavela_core::worksheet_file::parse_document(id, &imported.text)
        .expect("the imported worksheet reads back");
}

/// definitions indexed by range variables become loops (a recurrence, two indices, a
/// column with an offset); the plain `v[i] := e` stays as written.
#[test]
fn range_definitions_match_the_golden_worksheet() {
    let imported = import("range_loops");
    check_golden(fixtures().join("range_loops.expected.eqv"), &imported.text);
    check_golden(
        fixtures().join("range_loops.report.expected.txt"),
        &report_text(&imported),
    );
    let id = equavela_core::project::DocumentId::new("/t.eqv").unwrap();
    equavela_core::worksheet_file::parse_document(id, &imported.text)
        .expect("the imported worksheet reads back");
}

#[test]
fn a_variable_in_its_own_keyword_slot_belongs_to_the_keyword_before_it() {
    let imported = import("keywords");
    check_golden(fixtures().join("keywords.expected.eqv"), &imported.text);
    check_golden(
        fixtures().join("keywords.report.expected.txt"),
        &report_text(&imported),
    );
}

/// an `.xmcdz` is the same worksheet compressed with gzip.
#[test]
fn a_compressed_worksheet_imports_alike() {
    use std::io::Write;
    let bytes = std::fs::read(fixtures().join("basic.xmcd")).unwrap();
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(&bytes).unwrap();
    let packed = gz.finish().unwrap();
    let plain = import_xmcd_bytes(&bytes, "basic.xmcd").unwrap();
    let unpacked = import_xmcd_bytes(&packed, "basic.xmcdz").unwrap();
    assert_eq!(plain.text, unpacked.text);
}

/// an include whose absolute path is from another machine is found from the folder of the
/// importing file, by the longest end of its path, then by its name, then by the newest version.
#[test]
fn includes_are_found_from_the_importing_file() {
    let dir = tempfile::tempdir().unwrap();
    let sheets = dir.path().join("Matematica").join("Esempi");
    let libraries = dir.path().join("Matematica").join("Librerie");
    let moved = dir.path().join("Matematica").join("Nuove");
    for folder in [&sheets, &libraries, &moved] {
        std::fs::create_dir_all(folder).unwrap();
    }
    let library = r#"<worksheet xmlns="http://schemas.mathsoft.com/worksheet30" xmlns:ml="http://schemas.mathsoft.com/math30"><regions><region region-id="1" left="0" top="0"><math><ml:define><ml:id>k</ml:id><ml:real>2</ml:real></ml:define></math></region></regions></worksheet>"#;
    std::fs::write(libraries.join("Lib.xmcd"), library).unwrap();
    std::fs::write(moved.join("Moved.xmcd"), library).unwrap();
    std::fs::write(moved.join("Versioned08.xmcd"), library).unwrap();
    let reference = |href: &str, id: u32, top: u32| {
        format!(
            r#"<region region-id="{id}" left="0" top="{top}"><reference><originRef href="{href}"/></reference></region>"#
        )
    };
    let sheet = format!(
        r#"<worksheet xmlns="http://schemas.mathsoft.com/worksheet30" xmlns:ml="http://schemas.mathsoft.com/math30"><regions>{}{}{}{}</regions></worksheet>"#,
        reference(
            r"C:\Users\x\Desktop\Work\Matematica\Librerie\Lib.xmcd",
            1,
            0
        ),
        reference(
            r"C:\Users\x\Desktop\Work\Matematica\Librerie\Moved.xmcd",
            2,
            20
        ),
        reference(
            r"C:\Users\x\Desktop\Work\Matematica\Librerie\Versioned07.xmcd",
            3,
            40
        ),
        reference(
            r"C:\Users\x\Desktop\Work\Matematica\Librerie\Missing.xmcd",
            4,
            60
        ),
    );
    let path = sheets.join("Sheet.xmcd");
    std::fs::write(&path, sheet).unwrap();
    let imported = equavela_core::mcdx::import_xmcd(&path).unwrap();
    let includes: Vec<&str> = imported
        .report
        .includes
        .iter()
        .map(|(p, _)| p.as_str())
        .collect();
    assert_eq!(
        includes,
        [
            "../Librerie/Lib.eqv",
            "../Nuove/Moved.eqv",
            "../Nuove/Versioned08.eqv"
        ]
    );
    let codes: Vec<&str> = imported
        .report
        .issues
        .iter()
        .map(|i| i.code.as_str())
        .collect();
    assert_eq!(codes, ["include-version-substituted", "include-not-found"]);
    assert!(imported.text.contains("include: Missing.eqv"));
}

#[test]
fn xmcd_gravity_g_becomes_constant_unless_defined() {
    let undefined = r#"<worksheet xmlns="http://schemas.mathsoft.com/worksheet30" xmlns:ml="http://schemas.mathsoft.com/math30"><regions>
      <region region-id="1" left="0" top="0"><math><ml:define><ml:id>w</ml:id><ml:apply><ml:mult/><ml:real>2</ml:real><ml:id>g</ml:id></ml:apply></ml:define></math></region>
    </regions></worksheet>"#;
    let imported = import_xmcd_bytes(undefined.as_bytes(), "grav.xmcd").unwrap();
    assert!(
        imported.text.contains("w := 2·g@const"),
        "{}",
        imported.text
    );

    let defined = r#"<worksheet xmlns="http://schemas.mathsoft.com/worksheet30" xmlns:ml="http://schemas.mathsoft.com/math30"><regions>
      <region region-id="1" left="0" top="0"><math><ml:define><ml:id>g</ml:id><ml:real>10</ml:real></ml:define></math></region>
      <region region-id="2" left="0" top="20"><math><ml:define><ml:id>w</ml:id><ml:apply><ml:mult/><ml:real>2</ml:real><ml:id>g</ml:id></ml:apply></ml:define></math></region>
    </regions></worksheet>"#;
    let imported = import_xmcd_bytes(defined.as_bytes(), "defined_g.xmcd").unwrap();
    assert!(imported.text.contains("w := 2·g\""), "{}", imported.text);
    assert!(!imported.text.contains("g@const"), "{}", imported.text);
}

/// An OLE compound file with one small stream, `Contents`, as a File Input component stores it.
fn compound_file(contents: &[u8]) -> Vec<u8> {
    let mut file = vec![0u8; 512 * 5];
    file[..8].copy_from_slice(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]);
    file[30..32].copy_from_slice(&9u16.to_le_bytes());
    file[32..34].copy_from_slice(&6u16.to_le_bytes());
    file[44..48].copy_from_slice(&1u32.to_le_bytes());
    file[48..52].copy_from_slice(&1u32.to_le_bytes());
    file[56..60].copy_from_slice(&4096u32.to_le_bytes());
    file[60..64].copy_from_slice(&2u32.to_le_bytes());
    for (n, value) in [
        (0, 0xFFFF_FFFDu32),
        (1, 0xFFFF_FFFE),
        (2, 0xFFFF_FFFE),
        (3, 0xFFFF_FFFE),
    ] {
        file[512 + 4 * n..512 + 4 * n + 4].copy_from_slice(&value.to_le_bytes());
    }
    let mut entry = |at: usize, name: &str, first: u32, size: u32| {
        let units: Vec<u8> = name
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect();
        file[at..at + units.len()].copy_from_slice(&units);
        file[at + 64..at + 66].copy_from_slice(&(units.len() as u16).to_le_bytes());
        file[at + 116..at + 120].copy_from_slice(&first.to_le_bytes());
        file[at + 120..at + 124].copy_from_slice(&size.to_le_bytes());
    };
    let mini_sectors = contents.len().div_ceil(64);
    entry(1024, "Root Entry", 3, (64 * mini_sectors) as u32);
    entry(1024 + 128, "Contents", 0, contents.len() as u32);
    for n in 0..mini_sectors {
        let next = if n + 1 == mini_sectors {
            0xFFFF_FFFEu32
        } else {
            n as u32 + 1
        };
        file[1536 + 4 * n..1536 + 4 * n + 4].copy_from_slice(&next.to_le_bytes());
    }
    file[2048..2048 + contents.len()].copy_from_slice(contents);
    file
}

/// The `Contents` stream of a File Input component.
fn file_input_contents(
    rows: (u32, u32),
    cols: (u32, u32),
    flags: u32,
    format: u32,
    path: &str,
) -> Vec<u8> {
    let mfc = |text: &str| {
        let mut out = vec![0xFF, 0xFE, 0xFF, text.encode_utf16().count() as u8];
        out.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        out
    };
    let mut out = vec![0u8; 42];
    for value in [rows.0, rows.1, cols.0, cols.1, flags, format] {
        out.extend(value.to_le_bytes());
    }
    for text in [path, "", "", "A1"] {
        out.extend(mfc(text));
    }
    out
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let value = chunk
            .iter()
            .enumerate()
            .fold(0u32, |v, (i, b)| v | (*b as u32) << (16 - 8 * i));
        for i in 0..4 {
            out.push(if i <= chunk.len() {
                ALPHABET[(value >> (18 - 6 * i) & 63) as usize] as char
            } else {
                '='
            });
        }
    }
    out
}

/// A worksheet of File Input components: (output, disabled, `Contents`) each.
fn file_input_sheet(components: &[(&str, bool, Vec<u8>)]) -> String {
    use std::io::Write;
    let mut regions = String::new();
    let mut items = String::new();
    for (k, (output, disabled, contents)) in components.iter().enumerate() {
        let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gzip.write_all(&compound_file(contents)).unwrap();
        let item = base64(&gzip.finish().unwrap());
        regions.push_str(&format!(
            r#"<region region-id="{id}" left="0" top="{top}"><component clsid-buddy="01350083-1122-11DB-9380-000D56C6051A" item-idref="{id}" disable-calc="{disabled}"><inputs/><outputs><ml:id xml:space="preserve">{output}</ml:id></outputs></component></region>"#,
            id = k + 1,
            top = 40 * k,
        ));
        items.push_str(&format!(
            r#"<item item-id="{}" content-encoding="gzip">{item}</item>"#,
            k + 1
        ));
    }
    format!(
        r#"<worksheet xmlns="http://schemas.mathsoft.com/worksheet30" xmlns:ml="http://schemas.mathsoft.com/math30"><regions>{regions}</regions><binaryContent>{items}</binaryContent></worksheet>"#
    )
}

#[test]
fn a_file_input_component_reads_its_file() {
    const END: u32 = u32::MAX;
    let dir = tempfile::tempdir().unwrap();
    let sheets = dir.path().join("sheets");
    std::fs::create_dir_all(dir.path().join("data")).unwrap();
    std::fs::create_dir_all(&sheets).unwrap();
    std::fs::write(dir.path().join("data").join("count.txt"), "1 2\n3 4\n").unwrap();
    let sheet = file_input_sheet(&[
        // Text, relative path, from row 2 and column 1 to the end of the data.
        (
            "Ref",
            false,
            file_input_contents((2, END), (1, END), 4, 1, r"..\data\count.txt"),
        ),
        // Excel, absolute path, a closed range, comma decimals, disabled.
        (
            "B",
            true,
            file_input_contents((1, 121), (2, 12), 2, 3, r"C:\data\book.xls"),
        ),
        // Every row and column of a text file.
        (
            "C",
            false,
            file_input_contents((1, END), (1, END), 4, 1, r"..\data\count.txt"),
        ),
        // MATLAB: no reader.
        (
            "D",
            false,
            file_input_contents((1, END), (1, END), 0, 2, r"C:\data\model.mat"),
        ),
    ]);
    let path = sheets.join("Sheet.xmcd");
    std::fs::write(&path, sheet).unwrap();
    let imported = equavela_core::mcdx::import_xmcd(&path).unwrap();
    let report = report_text(&imported);
    assert!(
        imported
            .text
            .contains(r#"Ref := READFILE("../data/count.txt", "delimited", 2, 1)"#),
        "{}",
        imported.text
    );
    assert!(
        imported
            .text
            .contains(r#"B := READFILE("C:/data/book.xls", "Excel", [1; 121], [2; 12], NaN, ",")"#),
        "{}",
        imported.text
    );
    assert!(
        imported
            .text
            .contains(r#"C := READFILE("../data/count.txt", "delimited")"#),
        "{}",
        imported.text
    );
    assert_eq!(imported.report.regions_imported, 3, "{report}");
    assert!(report.contains("issue component-file-missing 2 the File Input data file `C:/data/book.xls` does not exist"), "{report}");
    assert!(report.contains("issue component-not-imported 4 the File Input component is not imported: MATLAB files have no reader"), "{report}");
    assert_eq!(
        imported.text.matches("enabled: false").count(),
        1,
        "{}",
        imported.text
    );
    assert!(!report.contains("count.txt"), "{report}");
}

#[test]
fn xml_indentation_in_a_text_is_not_text_and_the_symbol_font_is_greek() {
    let sheet = "<worksheet xmlns=\"http://schemas.mathsoft.com/worksheet30\"><regions>
\t\t<region region-id=\"1\" left=\"0\" top=\"0\" width=\"300\" height=\"15\">
\t\t\t<text use-page-width=\"false\">
\t\t\t\t<p style=\"Normal\">La <f family=\"Arial\" charset=\"0\">
\t\t\t\t\t\t<b>
\t\t\t\t\t\t\t<inlineAttr line-through=\"false\">f.d.t</inlineAttr>
\t\t\t\t\t\t</b>
\t\t\t\t\t</f>. del processo, u<f family=\"Symbol\" charset=\"2\" size=\"10\">
\t\t\t\t\t\t<inlineAttr font-weight=\"normal\">D</inlineAttr>
\t\t\t\t\t</f> di disturbo</p>
\t\t\t</text>
\t\t</region>
\t</regions></worksheet>";
    let imported = import_xmcd_bytes(sheet.as_bytes(), "text.xmcd").unwrap();
    assert!(!imported.text.contains('\t'), "{}", imported.text);
    assert!(imported.text.contains("f.d.t"), "{}", imported.text);
    assert!(imported.text.contains("uΔ"), "{}", imported.text);
    assert!(!imported.text.contains("uD"), "{}", imported.text);
    // One line high: no width of its own, so a wider font never wraps it.
    assert!(!imported.text.contains("width:"), "{}", imported.text);
}

#[test]
fn the_reference_transforms_are_written_with_dft_and_dftr() {
    let call = |name: &str| {
        format!(
            "<region region-id=\"1\" left=\"0\" top=\"0\"><math><ml:define><ml:id>c</ml:id><ml:apply><ml:id>{name}</ml:id><ml:id>v</ml:id></ml:apply></ml:define></math></region>"
        )
    };
    let sheet = |name: &str| {
        format!(
            "<worksheet xmlns=\"http://schemas.mathsoft.com/worksheet30\" xmlns:ml=\"http://schemas.mathsoft.com/math30\"><regions>{}</regions></worksheet>",
            call(name)
        )
    };
    for (name, expected) in [
        ("CFFT", "dft(w_fft)/(rows(w_fft)·cols(w_fft))"),
        ("ICFFT", "rows(w_fft)·cols(w_fft)·idft(w_fft)"),
        ("FFT", "dftr(w_fft)/rows(w_fft)"),
        ("IFFT", "2·(rows(w_fft) - 1)·idftr(w_fft)"),
        ("fft", "\\conj(dftr(w_fft))/√rows(w_fft)"),
        ("ifft", "√(2·(rows(w_fft) - 1))·idftr(\\conj(w_fft))"),
        ("cfft", "c := cfft(v)"),
    ] {
        let imported = import_xmcd_bytes(sheet(name).as_bytes(), "fft.xmcd").unwrap();
        assert!(
            imported.text.contains(expected),
            "{name}: {}",
            imported.text
        );
        // The argument is evaluated once, in a program.
        assert_eq!(
            imported.text.contains("w_fft ← v"),
            name != "cfft",
            "{name}"
        );
    }
}

/// Under vectorize, `max` with several arguments works element by element in Equavela and gives the
/// one largest value in the file: the imported call reduces each argument first.
#[test]
fn max_of_several_arguments_under_vectorize_keeps_its_value() {
    let import = |function: &str, vectorized: bool| {
        let call = format!(
            "<ml:apply><ml:id>{function}</ml:id><ml:sequence><ml:apply><ml:absval/><ml:id>Zm</ml:id></ml:apply><ml:real>0</ml:real></ml:sequence></ml:apply>"
        );
        let product = format!("<ml:apply><ml:mult/><ml:real>2</ml:real>{call}</ml:apply>");
        let value = if vectorized {
            format!("<ml:apply><ml:vectorize/>{product}</ml:apply>")
        } else {
            product
        };
        let sheet = format!(
            "<worksheet xmlns=\"http://schemas.mathsoft.com/worksheet30\" xmlns:ml=\"http://schemas.mathsoft.com/math30\"><regions><region region-id=\"1\" left=\"0\" top=\"0\"><math><ml:define><ml:id>c</ml:id>{value}</ml:define></math></region><region region-id=\"2\" left=\"0\" top=\"40\"><math><ml:define><ml:id>d</ml:id>{call}</ml:define></math></region></regions></worksheet>"
        );
        import_xmcd_bytes(sheet.as_bytes(), "max.xmcd")
            .unwrap()
            .text
    };
    for function in ["max", "min", "gcd", "lcm"] {
        let text = import(function, true);
        assert!(
            text.contains(&format!("\\vec(2·{function}({function}(|Zm|), 0))")),
            "{text}"
        );
        // Outside the arrow both conventions agree, and the call stays as it is.
        assert!(
            text.contains(&format!("d := {function}(|Zm|, 0)")),
            "{text}"
        );
        assert!(!import(function, false).contains(&format!("{function}({function}(")));
    }
    assert!(import("atan2", true).contains("\\vec(2·atan2(|Zm|, 0))"));
}

/// `match` and the lookups compare within TOL in the file and exactly in Equavela.
#[test]
fn match_and_the_lookups_receive_the_tolerance() {
    let import = |function: &str, last: &str| {
        let sheet = format!(
            "<worksheet xmlns=\"http://schemas.mathsoft.com/worksheet30\" xmlns:ml=\"http://schemas.mathsoft.com/math30\"><regions><region region-id=\"1\" left=\"0\" top=\"0\"><math><ml:define><ml:id>c</ml:id><ml:apply><ml:id>{function}</ml:id><ml:sequence><ml:id>zz</ml:id><ml:id>Wq</ml:id>{last}</ml:sequence></ml:apply></ml:define></math></region></regions></worksheet>"
        );
        import_xmcd_bytes(sheet.as_bytes(), "match.xmcd")
            .unwrap()
            .text
    };
    let modifier = |text: &str| format!("<ml:str xml:space=\"preserve\">{text}</ml:str>");
    for (function, last, expected) in [
        ("match", String::new(), "match(zz, Wq, TOL)"),
        ("match", modifier("eq"), "match(zz, Wq, \"eq\", TOL)"),
        ("match", modifier("not"), "match(zz, Wq, \"not\", TOL)"),
        ("match", modifier("near"), "match(zz, Wq, \"near\")"),
        (
            "lookup",
            "<ml:id>Rr</ml:id>".to_owned(),
            "lookup(zz, Wq, Rr, TOL)",
        ),
        (
            "vlookup",
            "<ml:real>1</ml:real>".to_owned(),
            "vlookup(zz, Wq, 1, TOL)",
        ),
    ] {
        let text = import(function, &last);
        assert!(text.contains(expected), "{expected}: {text}");
    }
}

/// The `svd` of an `.xmcd` stacks U over V in one matrix; its `svd2` is the nested `[s; U; Vᴴ]`.
#[test]
fn svd_and_svd2_of_an_xmcd_keep_their_forms() {
    let sheet = |name: &str| {
        format!(
            "<worksheet xmlns=\"http://schemas.mathsoft.com/worksheet30\" xmlns:ml=\"http://schemas.mathsoft.com/math30\"><regions><region region-id=\"1\" left=\"0\" top=\"0\"><math><ml:define><ml:id>c</ml:id><ml:apply><ml:id>{name}</ml:id><ml:id>A</ml:id></ml:apply></ml:define></math></region></regions></worksheet>"
        )
    };
    let svd = import_xmcd_bytes(sheet("svd").as_bytes(), "svd.xmcd").unwrap();
    assert!(svd.text.contains("stack(U, V)"), "{}", svd.text);
    let svd2 = import_xmcd_bytes(sheet("svd2").as_bytes(), "svd2.xmcd").unwrap();
    assert!(svd2.text.contains("[S; U; \\conj(V)ᵀ]"), "{}", svd2.text);
    assert!(!svd2.text.contains("svd2("), "{}", svd2.text);
}

/// `%` of an `.xmcd` is the unit percent: a hundredth, written with our postfix percent.
#[test]
fn the_percent_unit_is_a_hundredth() {
    let sheet = "<worksheet xmlns=\"http://schemas.mathsoft.com/worksheet30\" xmlns:ml=\"http://schemas.mathsoft.com/math30\"><regions><region region-id=\"1\" left=\"0\" top=\"0\"><math><ml:define><ml:id>fill</ml:id><ml:apply><ml:mult/><ml:real>35</ml:real><ml:id>%</ml:id></ml:apply></ml:define></math></region></regions></worksheet>";
    let imported = import_xmcd_bytes(sheet.as_bytes(), "percent.xmcd").unwrap();
    assert!(imported.text.contains("fill := 35·1%"), "{}", imported.text);
}

/// A region that is not calculated in the file is imported disabled: it gives no value to the
/// regions below it, and a name it alone defines is still a unit elsewhere.
#[test]
fn a_region_not_calculated_is_imported_disabled() {
    let sheet = r#"<worksheet xmlns="http://schemas.mathsoft.com/worksheet30" xmlns:ml="http://schemas.mathsoft.com/math30"><regions>
      <region region-id="1" left="0" top="0"><math disable-calc="false"><ml:define><ml:id>K</ml:id><ml:real>1</ml:real></ml:define></math></region>
      <region region-id="2" left="0" top="20"><math disable-calc="true"><ml:define><ml:id>K</ml:id><ml:real>2</ml:real></ml:define></math></region>
      <region region-id="3" left="0" top="40"><math disable-calc="true"><ml:define><ml:id>s</ml:id><ml:real>3</ml:real></ml:define></math></region>
      <region region-id="4" left="0" top="60"><math><ml:define><ml:id>t</ml:id><ml:apply><ml:mult/><ml:real>5</ml:real><ml:id>s</ml:id></ml:apply></ml:define></math></region>
      <region region-id="5" left="0" top="80"><text><p>See <region region-id="6"><math disable-calc="true"><ml:define><ml:id>c</ml:id><ml:real>7</ml:real></ml:define></math></region></p></text></region>
    </regions></worksheet>"#;
    let imported = import_xmcd_bytes(sheet.as_bytes(), "disabled.xmcd").unwrap();
    let text = &imported.text;
    let id = equavela_core::project::DocumentId::new("/t.eqv").unwrap();
    let document = equavela_core::worksheet_file::parse_document(id, text).unwrap();
    let enabled: Vec<bool> = document
        .document
        .regions
        .iter()
        .filter_map(|r| match &**r {
            equavela_core::project::DocumentRegion::Math(m) => Some(m.enabled),
            _ => None,
        })
        .collect();
    assert_eq!(enabled, [true, false, false, true], "{text}");
    assert!(text.contains("t := 5·s@unit"), "{text}");
    assert!(text.contains("{disabled}$c := 7$"), "{text}");
}

/// A math region of `.xmcd` at `top`; `kind` is its content.
fn math_at(id: u32, top: u32, content: &str) -> String {
    format!("<region region-id=\"{id}\" left=\"0\" top=\"{top}\"><math>{content}</math></region>")
}

fn call(name: &str, args: &[&str]) -> String {
    let args: String = args.iter().map(|a| a.to_string()).collect();
    format!("<ml:apply><ml:id>{name}</ml:id><ml:sequence>{args}</ml:sequence></ml:apply>")
}

fn function(name: &str, params: &[&str], body: &str) -> String {
    let params: String = params
        .iter()
        .map(|p| format!("<ml:id>{p}</ml:id>"))
        .collect();
    format!("<ml:define><ml:function><ml:id>{name}</ml:id><ml:boundVars>{params}</ml:boundVars></ml:function>{body}</ml:define>")
}

fn show(body: &str) -> String {
    format!("<ml:eval>{body}</ml:eval>")
}

fn import_regions(regions: &[String]) -> Imported {
    let sheet = format!(
        "<worksheet xmlns=\"http://schemas.mathsoft.com/worksheet30\" xmlns:ml=\"http://schemas.mathsoft.com/math30\"><regions>{}</regions></worksheet>",
        regions.concat()
    );
    import_xmcd_bytes(sheet.as_bytes(), "functions.xmcd").unwrap()
}

/// A function redefined from its own earlier definition takes a new name at every redefinition,
/// and every use takes the name of the definition it reads.
#[test]
fn a_function_redefined_from_its_earlier_definition_takes_a_new_name() {
    let x = "<ml:id>x</ml:id>";
    let body = |f: &str| format!("<ml:apply><ml:plus/>{f}<ml:real>1</ml:real></ml:apply>");
    let c_x = call("C", &[x]);
    let imported = import_regions(&[
        math_at(1, 0, &function("C", &["x"], &body(x))),
        math_at(2, 20, &show(&call("C", &["<ml:real>1</ml:real>"]))),
        math_at(3, 40, &function("C", &["x"], &body(&c_x))),
        math_at(4, 60, &show(&call("C", &["<ml:real>2</ml:real>"]))),
        math_at(5, 80, &function("C", &["x"], &body(&c_x))),
        math_at(6, 100, &function("D", &["C"], "<ml:id>C</ml:id>")),
        format!(
            "<region region-id=\"7\" left=\"0\" top=\"120\"><text><p>Now <region region-id=\"8\"><math>{}</math></region></p></text></region>",
            show(&call("C", &["<ml:real>3</ml:real>"]))
        ),
        // Defined anew, without the earlier one: the name is free again.
        math_at(9, 140, &function("C", &["x"], x)),
        math_at(10, 160, &show(&call("C", &["<ml:real>4</ml:real>"]))),
    ]);
    let text = &imported.text;
    for expected in [
        "C(x) := x + 1",
        "C(1) =",
        "C2(x) := C(x) + 1",
        "C2(2) =",
        "C3(x) := C2(x) + 1",
        "D(C) := C",
        "$C3(3) =$",
        "C(x) := x",
        "C(4) =",
    ] {
        assert!(text.contains(expected), "{expected}: {text}");
    }
    let report = report_text(&imported);
    assert!(
        report.contains("note function-renamed 3 `C` is redefined"),
        "{report}"
    );
    assert!(
        report.contains("note function-renamed 5 `C` is redefined"),
        "{report}"
    );
    assert_eq!(report.matches("function-renamed").count(), 2, "{report}");
}

/// The new name repeats no name of the worksheet and no built-in function, and after a digit the
/// number stands apart.
#[test]
fn the_new_name_of_a_redefined_function_is_free() {
    let x = "<ml:id>x</ml:id>";
    let twice = |name: &str, top: u32| {
        math_at(top, top, &function(name, &["x"], x))
            + &math_at(
                top + 1,
                top + 10,
                &function(name, &["x"], &call(name, &[x])),
            )
    };
    let text = import_regions(&[
        math_at(
            900,
            0,
            "<ml:define><ml:id>f2</ml:id><ml:real>1</ml:real></ml:define>",
        ),
        twice("f", 20),
        twice("F1", 40),
        twice("atan", 60),
    ])
    .text;
    for expected in ["f3(x) := f(x)", "F1_2(x) := F1(x)", "atan3(x) := atan(x)"] {
        assert!(text.contains(expected), "{expected}: {text}");
    }
}

/// A function that calls itself without an earlier definition is a recursion and keeps its name.
#[test]
fn a_recursive_function_keeps_its_name() {
    let n = "<ml:id>n</ml:id>";
    let less = format!("<ml:apply><ml:minus/>{n}<ml:real>1</ml:real></ml:apply>");
    let body = format!(
        "<ml:apply><ml:id>if</ml:id><ml:sequence>{n}{}<ml:real>1</ml:real></ml:sequence></ml:apply>",
        call("fact", &[&less])
    );
    let imported = import_regions(&[
        math_at(1, 0, &function("fact", &["n"], &body)),
        math_at(2, 20, &show(&call("fact", &["<ml:real>3</ml:real>"]))),
    ]);
    assert!(imported.text.contains("fact(3) ="), "{}", imported.text);
    assert!(!imported.text.contains("fact2"), "{}", imported.text);
    assert!(!report_text(&imported).contains("function-renamed"));
}

/// The math of a worksheet whose regions hold `content`, with its import.
fn math_of(content: &[String]) -> (Vec<String>, equavela_core::mcdx::Imported) {
    let regions: String = content
        .iter()
        .enumerate()
        .map(|(i, math)| {
            let (id, top) = (i + 1, 40 * i);
            format!("<region region-id=\"{id}\" left=\"10\" top=\"{top}\" width=\"200\" height=\"20\" align-y=\"{top}\"><math>{math}</math></region>")
        })
        .collect();
    let sheet = format!(
        "<worksheet xmlns=\"http://schemas.mathsoft.com/worksheet30\" xmlns:ml=\"http://schemas.mathsoft.com/math30\"><regions>{regions}</regions></worksheet>"
    );
    let imported = import_xmcd_bytes(sheet.as_bytes(), "sheet.xmcd").unwrap();
    let math = imported
        .text
        .lines()
        .filter_map(|line| line.trim().strip_prefix("math: "))
        .map(|text| text.trim_matches('"').to_owned())
        .collect();
    (math, imported)
}

/// An arrow and an equal sign in one region are one statement, with the unit of the number.
#[test]
fn an_arrow_and_a_number_are_one_statement() {
    let both = |unit: &str| {
        format!("<ml:eval><ml:symEval><ml:apply><ml:mult/><ml:id>k</ml:id><ml:id>x</ml:id></ml:apply><ml:command><ml:id>coeffs</ml:id></ml:command><ml:command><ml:id>x</ml:id></ml:command><ml:symResult><ml:id>k</ml:id></ml:symResult></ml:symEval>{unit}<result xmlns=\"http://schemas.mathsoft.com/math30\"><ml:real>1</ml:real></result></ml:eval>")
    };
    let define =
        |name: &str, value: String| format!("<ml:define><ml:id>{name}</ml:id>{value}</ml:define>");
    let unit = "<ml:unitOverride><ml:id>mm</ml:id></ml:unitOverride>";
    let (math, imported) = math_of(&[define("b", both("")), define("c", both(unit)), both("")]);
    assert_eq!(
        math,
        [
            "b := k·x →[coeffs, x] =",
            "c := k·x →[coeffs, x] = … mm",
            "k·x →[coeffs, x] =",
        ]
    );
    assert!(imported.report.issues.is_empty());
    assert_eq!(imported.report.regions_imported, 3);
}

/// `e → [a] → [b]` is one evaluation with the keywords of both arrows.
#[test]
fn two_arrows_in_a_row_are_one_evaluation() {
    let command = |items: &str| format!("<ml:command>{items}</ml:command>");
    let id = |name: &str| format!("<ml:id>{name}</ml:id>");
    let (math, imported) = math_of(&[format!(
        "<ml:symEval><ml:symEval>{}{}{}<ml:symResult>{}</ml:symResult></ml:symEval>{}<ml:symResult>{}</ml:symResult></ml:symEval>",
        id("F"),
        command(&id("invlaplace")),
        command(&format!("<ml:sequence>{}{}</ml:sequence>", id("explicit"), id("k"))),
        id("g"),
        command(&id("simplify")),
        id("h"),
    )]);
    assert_eq!(math, ["F →[invlaplace][explicit, k][simplify]"]);
    assert!(imported.report.issues.is_empty());
}
