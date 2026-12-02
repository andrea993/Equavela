//! Debug helper for: prints the imported text of the regions paired with the given `.xmcd`
//! region ids. `XMCD_DEBUG=<file> XMCD_DEBUG_IDS=a,b cargo test --test xmcd_debug -- --ignored --nocapture`
#[test]
#[ignore]
fn show_regions() {
    let (Ok(path), Ok(ids)) = (std::env::var("XMCD_DEBUG"), std::env::var("XMCD_DEBUG_IDS")) else {
        return;
    };
    let imported = equavela_core::mcdx::import_xmcd(std::path::Path::new(&path)).unwrap();
    let want: Vec<&str> = ids.split(',').collect();
    for (ours, source) in &imported.report.source_regions {
        if want.contains(&source.as_str()) {
            let start = imported.text.find(&format!("- id: {ours}\n")).unwrap_or(0);
            let block: String = imported.text[start..]
                .lines()
                .take(6)
                .collect::<Vec<_>>()
                .join(" | ");
            println!("{source} -> {block}");
        }
    }
}

/// Prints the whole imported worksheet text: `XMCD_DUMP=<file>`.
#[test]
#[ignore]
fn dump_text() {
    let Ok(path) = std::env::var("XMCD_DUMP") else {
        return;
    };
    let imported = equavela_core::mcdx::import_xmcd(std::path::Path::new(&path)).unwrap();
    println!("{}", imported.text);
}

/// Prints the includes found for `XMCD_DUMP=<file>`.
#[test]
#[ignore]
fn show_includes() {
    let Ok(path) = std::env::var("XMCD_DUMP") else {
        return;
    };
    let imported = equavela_core::mcdx::import_xmcd(std::path::Path::new(&path)).unwrap();
    for (p, f) in &imported.report.includes {
        println!("INCLUDE {p} <- {}", f.display());
    }
    for n in imported.report.notes.iter().chain(&imported.report.issues) {
        if n.code.starts_with("include") {
            println!("{} {}", n.code, n.message);
        }
    }
}

/// Writes `XMCD_EXPORT=<file>` as `.eqv` into `XMCD_EXPORT_DIR`, with every worksheet it includes,
/// at every depth, at the path its include names. An include not found near the worksheet is looked
/// up by file name in `XMCD_EXPORT_CORPUS`.
#[test]
#[ignore]
fn export_with_includes() {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    let (Ok(path), Ok(dir)) = (
        std::env::var("XMCD_EXPORT"),
        std::env::var("XMCD_EXPORT_DIR"),
    ) else {
        return;
    };
    fn walk(dir: &Path, out: &mut HashMap<String, PathBuf>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else if let Some(name) = path.file_name() {
                out.entry(name.to_string_lossy().to_lowercase())
                    .or_insert(path);
            }
        }
    }
    let mut by_name = HashMap::new();
    if let Ok(corpus) = std::env::var("XMCD_EXPORT_CORPUS") {
        walk(Path::new(&corpus), &mut by_name);
    }
    let dir = PathBuf::from(dir);
    let name = Path::new(&path)
        .file_stem()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let mut pending = vec![(dir.join(format!("{name}.eqv")), PathBuf::from(&path))];
    let mut done = std::collections::HashSet::new();
    while let Some((target, source)) = pending.pop() {
        if !done.insert(target.clone()) {
            continue;
        }
        let imported = match import_worksheet(&source) {
            Ok(imported) => imported,
            Err(error) => {
                println!("FAILED {}: {error}", source.display());
                continue;
            }
        };
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(&target, &imported.text).unwrap();
        println!("WROTE {} <- {}", target.display(), source.display());
        let folder = target.parent().unwrap().to_path_buf();
        for (include, file) in &imported.report.includes {
            pending.push((folder.join(include), file.clone()));
        }
        for issue in imported
            .report
            .issues
            .iter()
            .filter(|issue| issue.code == "include-not-found")
        {
            let quoted: Vec<&str> = issue.message.split('`').skip(1).step_by(2).collect();
            let [href, include] = quoted[..] else {
                continue;
            };
            let file_name = href
                .rsplit(['\\', '/'])
                .next()
                .unwrap_or(href)
                .to_lowercase();
            match by_name.get(&file_name) {
                Some(file) => pending.push((folder.join(include), file.clone())),
                None => println!("MISSING {href}"),
            }
        }
    }
}

/// An included worksheet in either format: the oldest one, `.mcd`, has its own importer.
fn import_worksheet(
    path: &std::path::Path,
) -> Result<equavela_core::mcdx::Imported, equavela_core::mcdx::ImportError> {
    let mcd = path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("mcd"));
    if mcd {
        equavela_core::mcdx::import_mcd(path)
    } else {
        equavela_core::mcdx::import_xmcd(path)
    }
}
