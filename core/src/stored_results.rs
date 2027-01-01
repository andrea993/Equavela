//! The results file of a worksheet (`.eqeval`): the results and plot data of its last calculation,
//! written next to the worksheet and read back when it is opened, so that a calculated worksheet
//! shows its results at once.
//!
//! Layout: the 8-byte magic, the length of the JSON header as a little-endian `u64`, the header,
//! then the payloads of the large real and complex matrices in the order of the header's
//! `binary` descriptors (column-major, little-endian, as the kernel protocol sends them).
//! Every value read back is validated like a value from the kernel.
//!
//! Format 4 adds the kernel state: one table of state values (the bytes of EqRuntime's
//! `state_bytes`, see `state.jl`) after the payloads, its length in the header's `state`. A shown
//! value the table holds is written as its index (`value_ref`) and not again as a kernel value, and
//! each entry that can be restored lists the index of the value of every name its region defines.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use crate::kernel::{BinaryDType, BinaryDescriptor, BinaryOrder};
use crate::kernel_value::{
    DimensionBase, DimensionComponent, KernelValue, MatrixStorage, QuantityMagnitude,
    RationalPower, BINARY_MATRIX_ELEMENT_THRESHOLD,
};
use crate::project::DocumentId;
use crate::session::{CellOutput, DisplayUnit, RegionFailure, RegionKey};

/// The extension of a results file.
pub const EXTENSION: &str = "eqeval";
/// The folder of a project that holds the results files of its worksheets.
pub const PROJECT_FOLDER: &str = ".equavela/results";

const MAGIC: &[u8; 8] = b"EQEVAL\0\x01";
/// The version of the header. A file of another version is ignored. Version 2 writes the document
/// of each key relative to the worksheet's folder; version 1 wrote it absolute and is still read.
const FORMAT: u32 = 4;
/// Format 3 is not read: it could point a shown value to the value of another region.
const FORMATS_READ: [u32; 3] = [1, 2, 4];

/// The stored result of one region.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredEntry {
    pub key: RegionKey,
    /// The fingerprint of the region's calculation when the result was stored: the result is
    /// shown again only while the region would calculate the same way.
    pub fingerprint: String,
    pub state: StoredState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<CellOutput>,
    /// How the region's names are bound again from the state table instead of being calculated;
    /// `None` when the region must be calculated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restore: Option<StoredRestore>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// The names a region binds from the state table, each with the index of its value, and whether
/// its code runs again (a region that defines functions: a definition calculates nothing).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredRestore {
    pub bindings: Vec<(String, u64)>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub code: bool,
}

/// What a results file holds: the entries and the state table their indices point into (empty
/// when there is none).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StoredResults {
    pub entries: Vec<StoredEntry>,
    pub state: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum StoredState {
    Value {
        value: Option<KernelValue>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        display_unit: Option<DisplayUnit>,
        /// The index of the value in the state table. Read back, `value` holds it too.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value_ref: Option<u64>,
    },
    Error {
        failure: RegionFailure,
    },
}

#[derive(Serialize, Deserialize)]
struct Header {
    format: u32,
    /// The version of the application that wrote the file: results of another version are not
    /// shown, since the runtime that calculated them may differ.
    app: String,
    entries: Vec<StoredEntry>,
    binary: Vec<BinaryDescriptor>,
    /// The length of the state table after the payloads.
    #[serde(default)]
    state: usize,
}

/// Where the results of the worksheet at `worksheet` are kept: in `project`'s results folder, under
/// the worksheet's path inside the project, or next to a standalone worksheet.
pub fn results_path(worksheet: &Path, project: Option<&Path>) -> PathBuf {
    let file = worksheet.with_extension(EXTENSION);
    match project.and_then(|root| {
        file.strip_prefix(root)
            .ok()
            .map(|relative| (root, relative))
    }) {
        Some((root, relative)) => root.join(PROJECT_FOLDER).join(relative),
        None => file,
    }
}

fn relative_document(document: &DocumentId, root: &DocumentId) -> DocumentId {
    DocumentId::new(&document.relative_to(root)).unwrap_or_else(|_| document.clone())
}

/// The bytes of a results file holding `results` of the worksheet `root`. The document of each key
/// is written relative to the worksheet's folder, so the results still match when the worksheet and
/// its includes are moved, copied or opened through another spelling of their path. The state table
/// keeps only the values an entry points to, each once.
pub fn encode(results: &StoredResults, root: &DocumentId) -> Vec<u8> {
    let table = table_values(&results.state).unwrap_or_default();
    let mut kept: Vec<&[u8]> = Vec::new();
    let mut renumbered: std::collections::HashMap<u64, u64> = std::collections::HashMap::new();
    let mut keep = |index: u64| -> Option<u64> {
        let bytes = *table.get(usize::try_from(index).ok()?)?;
        Some(*renumbered.entry(index).or_insert_with(|| {
            kept.push(bytes);
            kept.len() as u64 - 1
        }))
    };
    let mut binary = Vec::new();
    let mut payloads: Vec<u8> = Vec::new();
    let mut entries = Vec::with_capacity(results.entries.len());
    for entry in &results.entries {
        let state = match &entry.state {
            StoredState::Value {
                value,
                display_unit,
                value_ref,
            } => match value_ref.and_then(&mut keep) {
                Some(index) => StoredState::Value {
                    value: None,
                    display_unit: display_unit.clone(),
                    value_ref: Some(index),
                },
                None => StoredState::Value {
                    value: value
                        .as_ref()
                        .map(|value| packed(value, &mut binary, &mut payloads)),
                    display_unit: display_unit.clone(),
                    value_ref: None,
                },
            },
            StoredState::Error { failure } => {
                let mut failure = failure.clone();
                if let Some(blocker) = &mut failure.blocked_by {
                    blocker.document = relative_document(&blocker.document, root);
                }
                StoredState::Error { failure }
            }
        };
        let restore = entry.restore.as_ref().and_then(|restore| {
            let bindings = restore
                .bindings
                .iter()
                .map(|(name, index)| Some((name.clone(), keep(*index)?)))
                .collect::<Option<Vec<_>>>()?;
            Some(StoredRestore {
                bindings,
                code: restore.code,
            })
        });
        entries.push(StoredEntry {
            state,
            restore,
            key: RegionKey {
                document: relative_document(&entry.key.document, root),
                ..entry.key.clone()
            },
            ..entry.clone()
        });
    }
    let state = if kept.is_empty() {
        Vec::new()
    } else {
        state_table(&kept)
    };
    let header = serde_json::to_vec(&Header {
        format: FORMAT,
        app: env!("CARGO_PKG_VERSION").to_owned(),
        entries,
        binary,
        state: state.len(),
    })
    .expect("a results header serializes");
    let mut bytes = Vec::with_capacity(16 + header.len() + payloads.len() + state.len());
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&(header.len() as u64).to_le_bytes());
    bytes.extend_from_slice(&header);
    bytes.extend_from_slice(&payloads);
    bytes.extend_from_slice(&state);
    bytes
}

/// The results of a results file of the worksheet `root`, each key's document resolved against the
/// worksheet's folder and each shown value of the state table read back as a kernel value. `Err`
/// for a file that is not a results file of this format and version, or whose values are not
/// valid. An entry whose restore points outside the table loses its restore.
pub fn decode(bytes: &[u8], root: &DocumentId) -> Result<StoredResults, String> {
    let rest = bytes
        .strip_prefix(MAGIC.as_slice())
        .ok_or("not a results file")?;
    let (length, rest) = rest.split_first_chunk::<8>().ok_or("truncated header")?;
    let length = usize::try_from(u64::from_le_bytes(*length)).map_err(|_| "header too long")?;
    if rest.len() < length {
        return Err("truncated header".into());
    }
    let (header, mut data) = rest.split_at(length);
    let header: Header = serde_json::from_slice(header).map_err(|error| error.to_string())?;
    if !FORMATS_READ.contains(&header.format) || header.app != env!("CARGO_PKG_VERSION") {
        return Err("results of another version".into());
    }
    let mut payloads = Vec::with_capacity(header.binary.len());
    for descriptor in &header.binary {
        descriptor.validate().map_err(|error| error.to_string())?;
        if data.len() < descriptor.bytes {
            return Err("truncated payload".into());
        }
        let (payload, rest) = data.split_at(descriptor.bytes);
        payloads.push(payload.to_vec());
        data = rest;
    }
    if data.len() < header.state {
        return Err("truncated state".into());
    }
    let state = data[..header.state].to_vec();
    let table = if state.is_empty() {
        Vec::new()
    } else {
        table_values(&state)?
    };
    let entries = header
        .entries
        .into_iter()
        .map(|entry| {
            let state = match entry.state {
                StoredState::Value {
                    value_ref: Some(index),
                    display_unit,
                    ..
                } => {
                    let bytes = usize::try_from(index)
                        .ok()
                        .and_then(|index| table.get(index))
                        .ok_or("a value outside the state table")?;
                    StoredState::Value {
                        value: Some(display_value(bytes)?),
                        display_unit,
                        value_ref: Some(index),
                    }
                }
                StoredState::Value {
                    value: Some(value),
                    display_unit,
                    value_ref: None,
                } => StoredState::Value {
                    value: Some(
                        value
                            .materialize_shared(&header.binary, &payloads)
                            .map_err(|error| error.to_string())?,
                    ),
                    display_unit,
                    value_ref: None,
                },
                StoredState::Error { mut failure } => {
                    if let Some(blocker) = &mut failure.blocked_by {
                        blocker.document = root
                            .resolve(blocker.document.as_str())
                            .map_err(|error| error.to_string())?;
                    }
                    StoredState::Error { failure }
                }
                other => other,
            };
            let restore = entry.restore.filter(|restore| {
                restore
                    .bindings
                    .iter()
                    .all(|(_, index)| (*index as usize) < table.len())
            });
            let document = root
                .resolve(entry.key.document.as_str())
                .map_err(|error| error.to_string())?;
            Ok(StoredEntry {
                state,
                restore,
                key: RegionKey {
                    document,
                    ..entry.key
                },
                ..entry
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(StoredResults { entries, state })
}

// ---- state table ---------------------------------------------------------------------------

/// The values of a state table: a little-endian `u64` count, then each value as a `u64` length and
/// its bytes.
pub fn table_values(bytes: &[u8]) -> Result<Vec<&[u8]>, String> {
    let mut reader = Reader { bytes, at: 0 };
    let count = reader.u64()?;
    if count > (bytes.len() / 8) as u64 {
        return Err("truncated state".into());
    }
    let mut values = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let length = usize::try_from(reader.u64()?).map_err(|_| "truncated state")?;
        values.push(reader.take(length)?);
    }
    if reader.at != bytes.len() {
        return Err("trailing state bytes".into());
    }
    Ok(values)
}

/// A state table of `values`, each the bytes of one value.
pub fn state_table(values: &[&[u8]]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(8 + values.iter().map(|v| v.len() + 8).sum::<usize>());
    bytes.extend_from_slice(&(values.len() as u64).to_le_bytes());
    for value in values {
        bytes.extend_from_slice(&(value.len() as u64).to_le_bytes());
        bytes.extend_from_slice(value);
    }
    bytes
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], String> {
        let end = self
            .at
            .checked_add(count)
            .filter(|&end| end <= self.bytes.len())
            .ok_or("truncated state")?;
        let slice = &self.bytes[self.at..end];
        self.at = end;
        Ok(slice)
    }

    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }

    fn u64(&mut self) -> Result<u64, String> {
        Ok(u64::from_le_bytes(
            self.take(8)?.try_into().expect("8 bytes"),
        ))
    }

    fn f64(&mut self) -> Result<f64, String> {
        Ok(f64::from_le_bytes(
            self.take(8)?.try_into().expect("8 bytes"),
        ))
    }

    fn i64(&mut self) -> Result<i64, String> {
        Ok(i64::from_le_bytes(
            self.take(8)?.try_into().expect("8 bytes"),
        ))
    }
}

/// The kernel value that shows a value of the state table: what the kernel would send for it. A
/// value no region can show (a range, nothing, an array of another rank) is an error.
pub fn display_value(bytes: &[u8]) -> Result<KernelValue, String> {
    let mut reader = Reader { bytes, at: 0 };
    let value = read_display(&mut reader, 0)?;
    if reader.at != bytes.len() {
        return Err("trailing state bytes".into());
    }
    value
        .validate()
        .map_err(|error| error.to_string())
        .map(|()| value)
}

/// Skips an element type of an array (the tags of `state.jl`), returning its first tag.
fn skip_type(reader: &mut Reader, depth: usize) -> Result<u8, String> {
    if depth > 32 {
        return Err("state nested too deeply".into());
    }
    let tag = reader.u8()?;
    match tag {
        0x00..=0x04 | 0x08 => {}
        0x05 => {
            skip_type(reader, depth + 1)?;
            skip_dimension(reader)?;
        }
        0x06 => {
            skip_type(reader, depth + 1)?;
            skip_type(reader, depth + 1)?;
        }
        0x07 => {
            skip_type(reader, depth + 1)?;
            reader.u8()?;
        }
        _ => return Err(format!("unknown state type {tag}")),
    }
    Ok(tag)
}

fn skip_dimension(reader: &mut Reader) -> Result<(), String> {
    read_dimension(reader).map(|_| ())
}

fn read_dimension(reader: &mut Reader) -> Result<Vec<DimensionComponent>, String> {
    const BASES: [DimensionBase; 7] = [
        DimensionBase::Length,
        DimensionBase::Mass,
        DimensionBase::Time,
        DimensionBase::Current,
        DimensionBase::Temperature,
        DimensionBase::Amount,
        DimensionBase::Luminosity,
    ];
    let count = reader.u8()?;
    let mut components = Vec::with_capacity(usize::from(count));
    for _ in 0..count {
        let base = usize::from(reader.u8()?);
        let base = *base
            .checked_sub(1)
            .and_then(|index| BASES.get(index))
            .ok_or("invalid dimension")?;
        let numerator = i32::try_from(reader.i64()?).map_err(|_| "invalid dimension")?;
        let denominator = u32::try_from(reader.i64()?).map_err(|_| "invalid dimension")?;
        components.push(DimensionComponent {
            base,
            power: RationalPower(numerator, denominator),
        });
    }
    Ok(components)
}

fn read_display(reader: &mut Reader, depth: usize) -> Result<KernelValue, String> {
    if depth > 32 {
        return Err("state nested too deeply".into());
    }
    let tag = reader.u8()?;
    Ok(match tag {
        0x01 => KernelValue::real(reader.f64()?),
        0x02 => KernelValue::Complex {
            real: reader.f64()?.into(),
            imag: reader.f64()?.into(),
        },
        0x03 => KernelValue::real(reader.i64()? as f64),
        0x04 => {
            let length = usize::try_from(reader.u64()?).map_err(|_| "truncated state")?;
            KernelValue::String {
                value: String::from_utf8(reader.take(length)?.to_vec())
                    .map_err(|_| "invalid string")?,
            }
        }
        0x05 => {
            let magnitude = read_display(reader, depth + 1)?;
            let dimension = read_dimension(reader)?;
            let magnitude = match magnitude {
                KernelValue::Real { value } => QuantityMagnitude::Real { value },
                KernelValue::Complex { real, imag } => QuantityMagnitude::Complex { real, imag },
                _ => return Err("invalid quantity".into()),
            };
            if dimension.is_empty() {
                match magnitude {
                    QuantityMagnitude::Real { value } => KernelValue::Real { value },
                    QuantityMagnitude::Complex { real, imag } => {
                        KernelValue::Complex { real, imag }
                    }
                }
            } else {
                KernelValue::Quantity {
                    magnitude,
                    dimension,
                }
            }
        }
        0x07 => {
            let element = skip_type(reader, depth + 1)?;
            let rank = reader.u8()?;
            let (rows, cols) = match rank {
                1 => (
                    usize::try_from(reader.u64()?).map_err(|_| "invalid array")?,
                    1,
                ),
                2 => (
                    usize::try_from(reader.u64()?).map_err(|_| "invalid array")?,
                    usize::try_from(reader.u64()?).map_err(|_| "invalid array")?,
                ),
                _ => return Err("an array of this rank is not shown".into()),
            };
            let count = rows.checked_mul(cols).ok_or("invalid array")?;
            // Every element takes at least one byte: a count beyond the bytes left is corrupt.
            if count > reader.bytes.len() - reader.at {
                return Err("truncated state".into());
            }
            let mut values = Vec::with_capacity(count);
            for _ in 0..count {
                values.push(match element {
                    0x01 => KernelValue::real(reader.f64()?),
                    0x03 => KernelValue::real(reader.i64()? as f64),
                    0x02 => KernelValue::Complex {
                        real: reader.f64()?.into(),
                        imag: reader.f64()?.into(),
                    },
                    _ => read_display(reader, depth + 1)?,
                });
            }
            KernelValue::Matrix {
                rows,
                cols,
                storage: MatrixStorage::Inline { values },
            }
        }
        _ => return Err(format!("a state value of tag {tag} is not shown")),
    })
}

/// `value` with each large matrix of real or complex numbers moved to a payload.
fn packed(
    value: &KernelValue,
    binary: &mut Vec<BinaryDescriptor>,
    payloads: &mut Vec<u8>,
) -> KernelValue {
    let KernelValue::Matrix {
        rows,
        cols,
        storage: MatrixStorage::Inline { values },
    } = value
    else {
        return value.clone();
    };
    let dtype = if values.len() < BINARY_MATRIX_ELEMENT_THRESHOLD {
        None
    } else if values.iter().all(|v| matches!(v, KernelValue::Real { .. })) {
        Some(BinaryDType::F64Le)
    } else if values
        .iter()
        .all(|v| matches!(v, KernelValue::Complex { .. }))
    {
        Some(BinaryDType::C128Le)
    } else {
        None
    };
    let Some(dtype) = dtype else {
        return KernelValue::Matrix {
            rows: *rows,
            cols: *cols,
            storage: MatrixStorage::Inline {
                values: values.iter().map(|v| packed(v, binary, payloads)).collect(),
            },
        };
    };
    let start = payloads.len();
    for v in values {
        match v {
            KernelValue::Real { value } => {
                payloads.extend_from_slice(&value.as_f64().to_le_bytes())
            }
            KernelValue::Complex { real, imag } => {
                payloads.extend_from_slice(&real.as_f64().to_le_bytes());
                payloads.extend_from_slice(&imag.as_f64().to_le_bytes());
            }
            _ => unreachable!("checked above"),
        }
    }
    binary.push(BinaryDescriptor {
        bytes: payloads.len() - start,
        dtype,
        shape: vec![*rows, *cols],
        order: BinaryOrder::ColumnMajor,
    });
    KernelValue::Matrix {
        rows: *rows,
        cols: *cols,
        storage: MatrixStorage::Binary {
            index: binary.len() - 1,
            dtype,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::DocumentId;
    use crate::session::FailureKind;

    fn key(id: &str) -> RegionKey {
        RegionKey {
            document: DocumentId::new("/w/sheet.eqv").unwrap(),
            region_id: id.into(),
            instance: 0,
        }
    }

    fn entry(id: &str, state: StoredState) -> StoredEntry {
        StoredEntry {
            key: key(id),
            fingerprint: "f".into(),
            state,
            output: None,
            restore: None,
        }
    }

    fn matrix(rows: usize, cols: usize, values: Vec<KernelValue>) -> KernelValue {
        KernelValue::Matrix {
            rows,
            cols,
            storage: MatrixStorage::Inline { values },
        }
    }

    #[test]
    fn results_round_trip_with_large_matrices_as_payloads() {
        let reals = matrix(
            30,
            20,
            (0..600)
                .map(|i| KernelValue::real(i as f64 / 7.0))
                .collect(),
        );
        let mixed = matrix(
            300,
            2,
            (0..600)
                .map(|i| {
                    if i % 300 == 0 {
                        KernelValue::String {
                            value: "head".into(),
                        }
                    } else {
                        KernelValue::real(i as f64)
                    }
                })
                .collect(),
        );
        let entries = vec![
            entry(
                "a",
                StoredState::Value {
                    value: Some(reals),
                    display_unit: None,
                    value_ref: None,
                },
            ),
            entry(
                "b",
                StoredState::Value {
                    value: Some(mixed),
                    display_unit: None,
                    value_ref: None,
                },
            ),
            entry(
                "c",
                StoredState::Value {
                    value: None,
                    display_unit: None,
                    value_ref: None,
                },
            ),
            entry(
                "d",
                StoredState::Error {
                    failure: RegionFailure {
                        kind: FailureKind::Evaluation,
                        message: "undefined".into(),
                        span: None,
                        blocked_by: None,
                        julia_type: None,
                        package: None,
                    },
                },
            ),
        ];
        let root = DocumentId::new("/w/sheet.eqv").unwrap();
        let results = StoredResults {
            entries,
            state: Vec::new(),
        };
        let bytes = encode(&results, &root);
        // The real matrix travels as 600 doubles, not as JSON.
        assert!(bytes.len() < 600 * 8 + 600 * 40, "{} bytes", bytes.len());
        assert_eq!(decode(&bytes, &root).unwrap(), results);
    }

    /// The bytes `state_bytes` writes for `1.5`, for `"ab"` and for the 2 x 1 matrix `[1; 2]`.
    fn state_values() -> Vec<Vec<u8>> {
        let mut real = vec![0x01];
        real.extend_from_slice(&1.5_f64.to_le_bytes());
        let mut text = vec![0x04];
        text.extend_from_slice(&2_u64.to_le_bytes());
        text.extend_from_slice(b"ab");
        let mut matrix = vec![0x07, 0x01, 0x02];
        matrix.extend_from_slice(&2_u64.to_le_bytes());
        matrix.extend_from_slice(&1_u64.to_le_bytes());
        matrix.extend_from_slice(&1.0_f64.to_le_bytes());
        matrix.extend_from_slice(&2.0_f64.to_le_bytes());
        vec![real, text, matrix]
    }

    #[test]
    fn shown_values_and_bindings_point_into_one_pruned_state_table() {
        let values = state_values();
        let slices: Vec<&[u8]> = values.iter().map(Vec::as_slice).collect();
        let state = state_table(&slices);
        let shown = |index: u64| StoredState::Value {
            value: Some(KernelValue::real(0.0)),
            display_unit: None,
            value_ref: Some(index),
        };
        let mut a = entry("a", shown(2));
        a.restore = Some(StoredRestore {
            bindings: vec![("m_v1".into(), 2)],
            code: false,
        });
        let b = entry("b", shown(2));
        let root = DocumentId::new("/w/sheet.eqv").unwrap();
        let bytes = encode(
            &StoredResults {
                entries: vec![a, b],
                state,
            },
            &root,
        );
        let read = decode(&bytes, &root).unwrap();
        // Only the matrix is kept, once, and both entries and the binding point to it.
        assert_eq!(
            table_values(&read.state).unwrap(),
            vec![values[2].as_slice()]
        );
        let matrix = KernelValue::Matrix {
            rows: 2,
            cols: 1,
            storage: MatrixStorage::Inline {
                values: vec![KernelValue::real(1.0), KernelValue::real(2.0)],
            },
        };
        for entry in &read.entries {
            assert_eq!(
                entry.state,
                StoredState::Value {
                    value: Some(matrix.clone()),
                    display_unit: None,
                    value_ref: Some(0),
                }
            );
        }
        assert_eq!(
            read.entries[0].restore.as_ref().unwrap().bindings,
            vec![("m_v1".to_string(), 0)]
        );
        // The other values read back as what the kernel shows.
        assert_eq!(display_value(&values[0]).unwrap(), KernelValue::real(1.5));
        assert_eq!(
            display_value(&values[1]).unwrap(),
            KernelValue::String { value: "ab".into() }
        );
        // A range is bound, never shown; broken bytes fail.
        assert!(display_value(&[0x06]).is_err());
        assert!(display_value(&values[2][..10]).is_err());
        assert!(table_values(&[1, 0, 0, 0, 0, 0, 0, 0]).is_err());
    }

    #[test]
    fn other_files_are_refused() {
        let root = DocumentId::new("/w/sheet.eqv").unwrap();
        assert!(decode(b"format: equavela-worksheet/3", &root).is_err());
        let mut bytes = encode(
            &StoredResults {
                entries: vec![entry(
                    "a",
                    StoredState::Value {
                        value: Some(KernelValue::real(1.0)),
                        display_unit: None,
                        value_ref: None,
                    },
                )],
                state: Vec::new(),
            },
            &root,
        );
        bytes.truncate(bytes.len() - 3);
        assert!(decode(&bytes, &root).is_err());
    }

    #[test]
    fn keys_follow_the_worksheet_to_another_folder() {
        let value = StoredState::Value {
            value: Some(KernelValue::real(1.0)),
            display_unit: None,
            value_ref: None,
        };
        let at = |document: &str| StoredEntry {
            key: RegionKey {
                document: DocumentId::new(document).unwrap(),
                region_id: "r".into(),
                instance: 1,
            },
            ..entry("r", value.clone())
        };
        // An error that names the region it depends on, in the include.
        let failure = RegionFailure {
            kind: FailureKind::Blocked,
            message: "depends on r".into(),
            span: None,
            blocked_by: Some(at("E:/Users/me/project/lib/x.eqv").key),
            julia_type: None,
            package: None,
        };
        let mut blocked = at("E:/Users/me/project/worksheets/notes.eqv");
        blocked.state = StoredState::Error { failure };
        // The worksheet and an include beside it in another folder: the file names them relatively.
        let original = DocumentId::new("E:/Users/me/project/worksheets/notes.eqv").unwrap();
        let bytes = encode(
            &StoredResults {
                entries: vec![
                    at("E:/Users/me/project/worksheets/notes.eqv"),
                    at("E:/Users/me/project/lib/x.eqv"),
                    blocked,
                ],
                state: Vec::new(),
            },
            &original,
        );
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains("Users"), "{text}");
        // Opened from a copy elsewhere, the keys are the copy's documents.
        let copy = DocumentId::new("/home/me/copy/worksheets/notes.eqv").unwrap();
        let read = decode(&bytes, &copy).unwrap().entries;
        assert_eq!(
            read[0].key.document.as_str(),
            "/home/me/copy/worksheets/notes.eqv"
        );
        assert_eq!(read[1].key.document.as_str(), "/home/me/copy/lib/x.eqv");
        assert!(
            matches!(&read[2].state, StoredState::Error { failure }
                if failure.blocked_by.as_ref() == Some(&read[1].key)),
            "{:?}",
            read[2].state
        );
    }

    #[test]
    fn a_path_relative_to_a_worksheet_resolves_back() {
        let base = DocumentId::new("E:/a/b/sheet.eqv").unwrap();
        for (path, relative) in [
            ("E:/a/b/sheet.eqv", "sheet.eqv"),
            ("e:/a/b/c/inc.eqv", "c/inc.eqv"),
            ("E:/a/lib/x.eqv", "../lib/x.eqv"),
            ("D:/other/y.eqv", "D:/other/y.eqv"),
        ] {
            let document = DocumentId::new(path).unwrap();
            assert_eq!(document.relative_to(&base), relative);
            if relative != path {
                assert_eq!(
                    base.resolve(relative).unwrap().as_str().to_lowercase(),
                    path.to_lowercase()
                );
            }
        }
        let unc = DocumentId::new("//server/share/p/sheet.eqv").unwrap();
        assert_eq!(
            DocumentId::new("//server/share/q/x.eqv")
                .unwrap()
                .relative_to(&unc),
            "../q/x.eqv"
        );
        assert_eq!(
            DocumentId::new("//other/share/q/x.eqv")
                .unwrap()
                .relative_to(&unc),
            "//other/share/q/x.eqv"
        );
    }

    #[test]
    fn project_results_go_to_the_results_folder() {
        assert_eq!(
            results_path(Path::new("/p/sheets/a.eqv"), Some(Path::new("/p"))),
            Path::new("/p/.equavela/results/sheets/a.eqeval")
        );
        assert_eq!(
            results_path(Path::new("/w/a.eqv"), None),
            Path::new("/w/a.eqeval")
        );
    }
}
