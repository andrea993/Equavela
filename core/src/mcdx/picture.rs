//! The pictures of a text `.mcd` worksheet: bitmaps, Windows metafiles and the previews of embedded
//! objects, written as printable characters in the body of a region.

use super::mcd_binary::metafile_image;
use super::PX_TO_PT;
use crate::image::{resource_from_bytes, ImageResource, Resources};
use std::io::Write;

/// The first two bytes of a bitmap file, `BM`, as the number that starts its header line.
const BITMAP_MARK: &str = "19778 ";
/// The side of a cell of the worksheet grid, pixels: a metafile's box is counted in cells.
const CELL_PX: u32 = 8;
const MAX_SIDE_PX: u32 = 20_000;

pub(super) struct Picture {
    pub resource: ImageResource,
    /// Width and height on the page, points.
    pub size: [f64; 2],
    /// Whether it is the preview of an embedded object, whose own data is left out.
    pub embedded: bool,
}

/// The picture in the lines of a region, or `None` when the region is not one.
pub(super) fn read(lines: &[&str]) -> Option<Result<Picture, String>> {
    let head = lines.iter().take(2).find_map(|line| {
        let code = ["{60}\x1b", "{61}\x1b", "{66}\x1b"];
        let code = code.iter().find(|code| line.ends_with(**code))?;
        Some((*line, *code))
    });
    let (line, code) = head?;
    Some(if code.starts_with("{66}") {
        metafile(line, &lines[1..])
    } else {
        bitmap(lines).map(|picture| Picture {
            embedded: code.starts_with("{60}"),
            ..picture
        })
    })
}

/// The key of a picture among the resources of the worksheet; equal pictures are stored once.
pub(super) fn store(resources: &mut Resources, resource: ImageResource) -> String {
    if let Some((key, _)) = resources.iter().find(|(_, r)| **r == resource) {
        return key.clone();
    }
    let key = format!("img{}", resources.len() + 1);
    resources.insert(key.clone(), resource);
    key
}

/// The numbers of a line such as `{  68   305 0 0}{61}`, up to the first closing brace.
fn box_numbers(line: &str) -> Vec<u32> {
    let inside = line.trim_start_matches('{').split('}').next();
    let words = inside.unwrap_or_default().split_ascii_whitespace();
    words.filter_map(|word| word.parse().ok()).collect()
}

fn points(pixels: u32) -> f64 {
    super::round2(f64::from(pixels) * PX_TO_PT)
}

/// The bytes of the data lines: two characters, from `!` to `~`, are the digits of a number in base
/// 94, and the number is twelve bits. The data ends at the character 0x11.
fn bytes_of(lines: &[&str]) -> Result<Vec<u8>, String> {
    let digits: Vec<u32> = lines
        .iter()
        .flat_map(|line| line.chars())
        .take_while(|c| *c != '\x11')
        .filter(|c| ('!'..='~').contains(c))
        .map(|c| u32::from(c) - u32::from('!'))
        .collect();
    let mut bytes = Vec::with_capacity(digits.len() * 3 / 4 + 2);
    for group in digits.chunks(4) {
        let twelve = |pair: &[u32]| match pair {
            [high, low] if high * 94 + low < 4096 => Ok(high * 94 + low),
            _ => Err("its data is damaged".to_owned()),
        };
        let first = twelve(&group[..group.len().min(2)])?;
        bytes.push((first >> 4) as u8);
        if group.len() > 2 {
            let second = twelve(&group[2..])?;
            bytes.push(((first & 15) << 4 | second >> 8) as u8);
            bytes.push(second as u8);
        }
    }
    Ok(bytes)
}

/// A bitmap: a line with its box (height before width, pixels), the file header and the bitmap
/// header as numbers, then the colours and the rows. An embedded object has the same lines after
/// its own data, for what it shows on the page.
fn bitmap(lines: &[&str]) -> Result<Picture, String> {
    let start = lines
        .iter()
        .position(|line| line.starts_with(BITMAP_MARK))
        .filter(|start| *start > 0 && start + 1 < lines.len())
        .ok_or("no bitmap in the picture")?;
    let header: Vec<&str> = lines[start + 1].split_ascii_whitespace().collect();
    let number = |at: usize| header.get(at).and_then(|word| word.parse::<u32>().ok());
    let (Some(width), Some(height), Some(depth)) = (number(1), number(2), number(4)) else {
        return Err("the header of its bitmap is not readable".into());
    };
    if width == 0 || height == 0 || width > MAX_SIDE_PX || height > MAX_SIDE_PX {
        return Err(format!("its bitmap is {width} by {height} pixels"));
    }
    if (depth != 4 && depth != 8) || number(5) != Some(0) {
        return Err(format!("its bitmap has {depth} bits per pixel"));
    }
    let data = bytes_of(&lines[start + 2..])?;
    let (colours, rows) = data
        .split_at_checked(4 << depth)
        .ok_or("the colours of its bitmap are cut")?;
    // A stored row is padded to four bytes; the image keeps the bytes that hold pixels.
    let stored = (width * depth).div_ceil(32) as usize * 4;
    let used = (width * depth).div_ceil(8) as usize;
    let rows = unpack_rows(rows, height as usize, stored, used)?;
    let (resource, _) = resource_from_bytes(&png(width, height, depth as u8, colours, &rows)?)
        .map_err(|e| e.to_string())?;
    let size = match box_numbers(lines[start - 1])[..] {
        [h, w, ..] if h > 0 && w > 0 => [points(w), points(h)],
        _ => [points(width), points(height)],
    };
    Ok(Picture {
        resource,
        size,
        embedded: false,
    })
}

/// The rows from the top, each after the 0 that names its PNG filter. A row is stored as its length
/// (two bytes), a letter and its bytes, from the bottom of the picture: after `n` the bytes as they
/// are, after `y` pairs of a count and the byte it repeats.
fn unpack_rows(
    mut data: &[u8],
    height: usize,
    stored: usize,
    used: usize,
) -> Result<Vec<u8>, String> {
    let mut rows = Vec::with_capacity(height);
    for _ in 0..height {
        let cut = "a row of its bitmap is damaged";
        let (length, rest) = data.split_first_chunk::<2>().ok_or(cut)?;
        let length = usize::from(u16::from_le_bytes(*length));
        let (row, rest) = rest.split_at_checked(length).ok_or(cut)?;
        data = rest;
        let row = match row.split_first() {
            Some((b'n', bytes)) => bytes.to_vec(),
            Some((b'y', pairs)) => pairs
                .as_chunks::<2>()
                .0
                .iter()
                .flat_map(|pair| std::iter::repeat_n(pair[1], usize::from(pair[0])))
                .collect(),
            _ => return Err(cut.into()),
        };
        if row.len() != stored {
            return Err(cut.into());
        }
        rows.push(row);
    }
    let from_top = rows.iter().rev();
    Ok(from_top
        .flat_map(|row| std::iter::once(0).chain(row[..used].iter().copied()))
        .collect())
}

/// A PNG file with a palette. `colours` are blue, green, red and an unused byte each.
fn png(width: u32, height: u32, depth: u8, colours: &[u8], rows: &[u8]) -> Result<Vec<u8>, String> {
    let mut header = Vec::new();
    header.extend_from_slice(&width.to_be_bytes());
    header.extend_from_slice(&height.to_be_bytes());
    header.extend_from_slice(&[depth, 3, 0, 0, 0]);
    let palette: Vec<u8> = colours
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|c| [c[2], c[1], c[0]])
        .collect();
    let mut packed = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    packed.write_all(rows).map_err(|e| e.to_string())?;
    let packed = packed.finish().map_err(|e| e.to_string())?;

    let mut file = b"\x89PNG\r\n\x1a\n".to_vec();
    for (name, body) in [
        (b"IHDR", &header),
        (b"PLTE", &palette),
        (b"IDAT", &packed),
        (b"IEND", &Vec::new()),
    ] {
        file.extend_from_slice(&(body.len() as u32).to_be_bytes());
        let mut crc = flate2::Crc::new();
        crc.update(name);
        crc.update(body);
        file.extend_from_slice(name);
        file.extend_from_slice(body);
        file.extend_from_slice(&crc.sum().to_be_bytes());
    }
    Ok(file)
}

/// A metafile: a line with its box in grid cells (height before width), the length of the data, its
/// mapping mode and its own size in pixels, then the data.
fn metafile(line: &str, data: &[&str]) -> Result<Picture, String> {
    let resource = metafile_image(&bytes_of(data)?)?;
    let numbers = box_numbers(line);
    let &[rows, columns, _, _, _, height, width, ..] = &numbers[..] else {
        return Err("the box of its metafile is not readable".into());
    };
    // The cells are whole: a picture that was not resized has its own size.
    let side = |cells: u32, own: u32| {
        if own > 0 && (own / CELL_PX).abs_diff(cells) <= 1 {
            points(own)
        } else {
            points(cells.max(1) * CELL_PX)
        }
    };
    Ok(Picture {
        resource,
        size: [side(columns, width), side(rows, height)],
        embedded: false,
    })
}

#[cfg(test)]
mod tests {
    use super::super::mcd::import_mcd_bytes;
    use super::super::Imported;
    use super::*;
    use crate::image::{raster_size, ImageMedia};

    /// `bytes` as the file writes them, in lines of 252 characters.
    fn written(bytes: &[u8]) -> String {
        let mut bytes = bytes.to_vec();
        bytes.resize(bytes.len().div_ceil(3) * 3, 0);
        let mut text = String::new();
        for group in bytes.chunks(3) {
            let all = u32::from_be_bytes([0, group[0], group[1], group[2]]);
            for twelve in [all >> 12, all & 0xfff] {
                for digit in [twelve / 94, twelve % 94] {
                    text.push(char::from(b'!' + digit as u8));
                }
            }
            if text.len() % 254 == 252 {
                text.push_str("\r\n");
            }
        }
        text
    }

    /// A bitmap of 3 by 2 pixels with 16 colours: the lower row is written as it is, the upper one
    /// as repetitions.
    fn bitmap_lines(rows: &[u8]) -> String {
        let mut data = vec![0; 64];
        data[4..8].copy_from_slice(&[10, 20, 30, 0]);
        data.extend_from_slice(rows);
        format!(
            "19778 126 0 0 108\r\n40 3 2 1 4 0 8 0 0 0 0\r\n{}\r\n",
            written(&data)
        )
    }

    const ROWS: &[u8] = &[
        5, 0, b'n', 0x10, 0x10, 0, 0, // the lower row
        5, 0, b'y', 2, 0x11, 2, 0, // the upper row
    ];

    fn import(body: &str) -> Imported {
        let file = format!(".MCAD 304020000 1 76\r\n.EQN 4 3 11 0 0\r\n{body}\x11\r\n");
        import_mcd_bytes(file.as_bytes(), "picture.mcd").unwrap()
    }

    #[test]
    fn reads_the_rows_of_a_bitmap_from_the_bottom() {
        let lines = format!("{{   20    30 0 0}}{{61}}\x1b\r\n{}", bitmap_lines(ROWS));
        let lines: Vec<&str> = lines.split("\r\n").collect();
        let picture = read(&lines).unwrap().unwrap();
        // The box is the height, then the width, in pixels.
        assert_eq!(picture.size, [22.5, 15.0]);
        let png = &picture.resource.data;
        assert_eq!(raster_size(ImageMedia::Png, png), Some((3, 2)));
        // The second colour, red first.
        let palette = png.windows(4).position(|w| w == b"PLTE").unwrap() + 4;
        assert_eq!(png[palette + 3..palette + 6], [30, 20, 10]);
        let rows = unpack_rows(ROWS, 2, 4, 2).unwrap();
        assert_eq!(rows, [0, 0x11, 0x11, 0, 0x10, 0x10]);
    }

    #[test]
    fn imports_a_bitmap_and_the_preview_of_an_embedded_object() {
        let imported = import(&format!(
            "{{   20    30 0 0}}{{61}}\x1b\r\n{}",
            bitmap_lines(ROWS)
        ));
        assert!(
            imported.text.contains("resource: img1"),
            "{}",
            imported.text
        );
        assert!(imported.report.issues.is_empty() && imported.report.notes.is_empty());

        // The object's own data has the characters that make other formulas plots.
        let object = format!(
            "{{Microsoft_Windows 0 9}}\r\n{{60}}\x1b\r\n!!&!!&!!@!!&!!&!!\r\n{{  0     0 0 0}}\r\n{}",
            bitmap_lines(ROWS)
        );
        let imported = import(&object);
        assert!(
            imported.text.contains("resource: img1"),
            "{}",
            imported.text
        );
        // Without a box the picture has the size of its bitmap.
        assert!(imported.text.contains("[2.25, 1.5]"), "{}", imported.text);
        assert_eq!(imported.report.notes[0].code, "embedded-object-as-picture");
    }

    #[test]
    fn a_damaged_bitmap_is_reported() {
        for rows in [&ROWS[..9], &[5, 0, b'x', 0, 0, 0, 0], &[3, 0, b'y', 9, 0]] {
            let body = format!("{{   20    30 0 0}}{{61}}\x1b\r\n{}", bitmap_lines(rows));
            let imported = import(&body);
            assert_eq!(imported.report.issues[0].code, "picture-not-imported");
            assert_eq!(imported.report.regions_imported, 0);
        }
    }

    #[test]
    fn imports_a_metafile_measured_from_its_window() {
        let records: [&[i16]; 5] = [
            &[0x020B, 98, 104],
            &[0x020C, 80, 160],
            // A font with the output precision 2.
            &[0x02FB, 12, 0, 0, 0, 400, 0, 0, 2, 0, 0x41],
            &[0x0214, 112, 151],
            &[0x0213, 130, 200],
        ];
        let words: usize = records.iter().map(|r| r.len() + 2).sum::<usize>() + 9 + 3;
        let mut wmf = vec![1, 0, 9, 0, 0, 3];
        wmf.extend_from_slice(&(words as u32).to_le_bytes());
        wmf.extend_from_slice(&[1, 0, 20, 0, 0, 0, 0, 0]);
        for record in records {
            wmf.extend_from_slice(&(record.len() as u32 + 2).to_le_bytes());
            wmf.extend(record.iter().flat_map(|value| value.to_le_bytes()));
        }
        wmf.extend_from_slice(&[3, 0, 0, 0, 0, 0]);
        let data = written(&wmf);
        // The box counts cells of 8 pixels: 80 by 160 pixels, as large as the metafile is.
        let imported = import(&format!(
            "{{   10    20 99 0 8 83 165}}{{66}}\x1b\r\n{data}"
        ));
        let text = &imported.text;
        assert!(text.contains("viewBox=\"0 0 160 80\""), "{text}");
        assert!(text.contains("M 47 14"), "{text}");
        assert!(text.contains("[123.75, 62.25]"), "{text}");
        // Resized to 20 by 40 cells.
        let imported = import(&format!(
            "{{   20    40 99 0 8 83 165}}{{66}}\x1b\r\n{data}"
        ));
        assert!(imported.text.contains("[240, 120]"), "{}", imported.text);
    }
}
