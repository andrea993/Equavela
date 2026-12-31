# Changelog

The notable changes of each tagged release of Equavela. Releases before 0.1.1-alpha.11 were not
tagged and are not listed.

## [Unreleased]

## [0.1.1-alpha.16] - 2026-12-31

### Security

- A worksheet that is not trusted cannot write files: a region that names `WRITEPRN`, `WRITECSV` or
  another function that writes is not evaluated until you trust the worksheet. The functions that
  read files still work without trust. Imported worksheets, and recovered worksheets that were never
  saved, start untrusted.
- "Trust this worksheet…" in the command palette trusts a worksheet that has no Julia block.

### Added

- Functions with optional parameters: `f(x, n ← 2) := x^n` gives `f(3) = 9` and `f(3, 3) = 27`. The
  default can use the parameters before it and the names of the worksheet, and is calculated at each
  call: `g(v, k ← rows(v))`. Local functions of a program and symbolic evaluation accept them too.
- `match`, `lookup`, `vlookup`, `hlookup` and `vhlookup` take an optional tolerance, 0 by default:
  `match(z, A, 0.01)`.

### Changed

- `polyint`, `polyiter`, `rationalint`, `predict`, `bspline`, `relax`, `multigrid` and the
  finite-difference derivative have new implementations, written from the mathematical definitions or
  based on Richardson.jl. Apart from rounding, their results change only where noted below.

### Fixed

- `rationalint` gives the right value when some of the data are equal or zero; it gave an error or a
  wrong number. Data that no such function passes through are an error.
- `predict` continues a constant series; it gave `NaN`.
- `READFILE` and `READTEXT` find the separator in files with a title, a blank line or a line with a
  single number: each row came back as one text. Columns aligned with several spaces no longer give
  extra `NaN` columns, and a decimal comma is no longer taken for the separator.
- Imported worksheets search with `match` and the lookup functions within `TOL`, as they did where
  they were written. A maximum with rounding noise was not found.
- Under the vectorize arrow, the transpose and the functions of whole arrays (`max`, `mean`, `sort`,
  `stack`, `eigenvals`, ...) act on the array. They acted on each element: `\vec(A·Bᵀ)` ignored the
  transpose. `max`, `min`, `gcd` and `lcm` with several arguments still work element by element:
  `\vec(max(A, 0))` limits each element, and an imported worksheet that uses this form keeps its values.

## [0.1.1-alpha.15] - 2026-12-30

### Fixed

- Regions, plots and inline equations whose calculation is switched off in an `.xmcd` worksheet are
  imported disabled. They were imported enabled, and could replace a value defined above them.
- Double integrals of a function with jumps, such as the area of a polygon, no longer run for
  minutes or fail with "integral did not converge": a nested integral accepts the accuracy `TOL` when
  the full accuracy is not reached soon.

## [0.1.1-alpha.14] - 2026-12-30

### Added

- Error bars: an Error trace type in the Plot tab, drawn with caps. Error bars are imported from
  `.mcdx` worksheets, and two consecutive error traces of an `.xmcd` plot become one error bar trace.
- The manual describes error bars.
- A content security policy for the application pages: only Equavela's own scripts, no remote
  content.
- `CONTRIBUTING.md`, `SECURITY.md` and this changelog.

### Changed

- The Plot tab typesets the axis display unit as a unit, as the plot does.
- The import dialog is titled "Import .mcdx, .xmcd or .mcd worksheet".

### Fixed

- The drop-downs of the Plot and Traces tabs are no longer clipped on Linux (WebKitGTK).
- Recalculating, editing or saving a project worksheet right after a calculation no longer fails with
  "project is busy" when the disk is slow.

## [0.1.1-alpha.13] - 2026-12-29

### Added

- Several windows in one application process: open a new window, move a worksheet to a new window,
  close a window.
- The column and row operators accept a vector of indices.
- A comma in the index of a column or row operator, or in the range of a `for` loop, makes a stepped
  range.
- Autocomplete offers and inserts worksheet names with a literal subscript.
- Editor: Shift+Enter at the start of a cell, local functions in call arguments, and Tab to accept a
  suggestion.

### Changed

- A local definition whose left side cannot be defined is kept as written.
- The Windows installer is compressed file by file instead of as one solid block.

## [0.1.1-alpha.12] - 2026-12-12

### Added

- Smart guides: dragged regions, alone or as a group, snap to guides and the guide lines are drawn;
  when an edge lines up, only the edges are drawn. The guides use the baseline of the first line of
  math and text regions.
- A worksheet grid with a settable step; a drag snaps to a coarse grid live. Smart guides are a user
  setting.
- The grid and the smart guides reach the margins and the draft view. Guides outside the margins
  have their own setting, and the draft grid runs beyond the paper.
- The manual covers the grid and the smart guides.

## [0.1.1-alpha.11] - 2026-12-09

### Added

- Symbolic transforms handle steps, impulses and symbolic shifts.
- Piecewise symbolic results are written as functions, `if()` or a program.

### Changed

- The Z transform of a Dirac impulse is an error.

[Unreleased]: https://github.com/andrea993/Equavela/compare/v0.1.1-alpha.16...HEAD
[0.1.1-alpha.16]: https://github.com/andrea993/Equavela/compare/v0.1.1-alpha.15...v0.1.1-alpha.16
[0.1.1-alpha.15]: https://github.com/andrea993/Equavela/compare/v0.1.1-alpha.14...v0.1.1-alpha.15
[0.1.1-alpha.14]: https://github.com/andrea993/Equavela/compare/v0.1.1-alpha.13...v0.1.1-alpha.14
[0.1.1-alpha.13]: https://github.com/andrea993/Equavela/compare/v0.1.1-alpha.12...v0.1.1-alpha.13
[0.1.1-alpha.12]: https://github.com/andrea993/Equavela/compare/v0.1.1-alpha.11...v0.1.1-alpha.12
[0.1.1-alpha.11]: https://github.com/andrea993/Equavela/releases/tag/v0.1.1-alpha.11
