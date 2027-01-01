# Changelog

The notable changes of each tagged release of Equavela. Releases before 0.1.1-alpha.11 were not
tagged and are not listed.

## [Unreleased]

## [0.1.1-alpha.17] - 2027-01-01

### Added

- Plots: the size of the plot title, of the axis titles and units, and of the axis numbers, in the
  Labels group of the Plot tab.
- New window (`Ctrl+Shift+N`, File tab and command palette) opens another Equavela window, as starting
  the application again does.
- Plots: the Dirac impulses `δ_ℝ` of a function are drawn as arrows, with the weight as the height. The
  plot of such a function stopped with an error, or left the impulses out.
- `impulses(f, a, b)` lists the Dirac impulses of a function between two limits: a matrix with the
  position and the weight of each.
- Symbolic: the keyword `syms` keeps names as symbols in one evaluation, even when they have a value:
  with `K := 3`, `K·x →[syms, K]` gives `K·x`.
- Symbolic: an equal sign after the arrow shows the symbolic result and then its number, with a unit if one is
  typed: `b := e →[coeffs, z] =`.
- Symbolic: the keyword `explicit` keeps every name as a symbol, except the ones listed after it, which take
  their value: `→[explicit, k]`.
- Fast Symbolic: Substitute from Clipboard replaces the selected variable or expression everywhere in the formula
  with the expression copied before.

### Changed

- A definition with range variables anywhere in the indices of its left side repeats by itself, for every
  value in order: `d[k + 1] := d[k]·2`, `L[i, j] := i + j`, `X⟨i + 1⟩ := …` and `[q[i]; c[i]] := [i²; i³]`. Only
  `x[i]` and `X⟨i⟩` did, and the others stopped with an error. A program needs a `for` loop, as before.
- `10·i + j =` with two or more range variables shows one value for each combination, in a column. It was an error.
- Import: a definition such as `d[k + 1] := d[k]·2` of an `.xmcd` or `.mcd` stays as it was written. It became a
  program with a loop.
- Symbolic: `collect, x` writes the terms in falling powers of `x`, `(a + b)·x^2 + c·x + 1`. In a fraction both the
  numerator and the denominator are collected and ordered. A coefficient with `e^(-a)` no longer puts the whole
  polynomial over `e^a`.
- Symbolic: `coeffs, x` on a fraction gives a vector of two vectors, the coefficients of the numerator and those of
  the denominator. It was an error.
- Fast Symbolic: the option Worksheet variables starts off, so `K` stays a symbol in the result even when it has
  a value. Turn it on to put the values of the worksheet in.
- `K := K` makes the worksheet forget `K`: below it the name is a letter in the symbolic evaluations and
  undefined in the numeric ones, and a built-in of the same name is visible again. It kept the number of
  `K` and forgot it in the symbolic evaluations only.
- Import: an `.xmcd` or `.mcd` worksheet where `K := K` makes `K` a symbol and its number is still used
  below has the keyword `syms, K` in the symbolic evaluations instead. `clear(K)` of an `.mcdx` becomes
  `K := K`; it had no effect.
- Import: a function redefined from its own earlier definition, such as `C(x) := max(0, C(x))`, takes
  a new name (`C2`, then `C3`, …) in that definition and in the formulas, plots and texts below it. It
  was read as a function that calls itself without end, and stopped with an error. The import report
  lists the functions renamed.
- Import: an `.mcdx` brings its grid: whether it is shown, and its size as the nearest step (15 pt for
  Standard, 6 pt for Fine).
- A number can be indexed at its first position and gives itself, as in Julia: `(vᵀ·v)[0]`, common in old
  worksheets, was an error. Any other index of a number says what is wrong.

### Fixed

- In a definition that repeats, the name of the array alone is its value from before the definition:
  `v[i] := v[i]/max(v)` divides every element by the same number. The maximum changed during the calculation.
- Import `.mcd`: the matrices and vectors of the text files came in with the cells in reverse order.
- Import `.mcd`: units that the worksheet does not define (`kg`, `m`) are units, `g` is standard gravity, and a
  definition such as `d[k + 1] := d[k]·q` loops over its range, as for an `.xmcd`.
- Import `.mcd`: the sum of a vector, the conjugate, ranges with a second value, tables of values, `while` and
  `otherwise`, and the Greek letters of DOS files are read. Many formulas that were left out come in.
- Import `.mcd`: the pictures of the text files come in: bitmaps, Windows metafiles and, as a picture, what an
  embedded object shows. A metafile whose window does not start at 0 is no longer cut.
- Import `.mcd`: the page breaks of the binary files are kept.
- Import `.mcd`: a formula that cannot be read whole is reported. Its first part was imported alone.
- Import `.mcd`: some encrypted files opened as an empty worksheet. They are refused with the reason.
- PDF and print: the red underline of an error is drawn, as on screen. A formula with an error looked like
  a correct one on paper.
- Plots: the error of a limit, of an axis unit or of a reference line is printed too, and several errors
  stand one under the other. They were on the screen only, drawn over each other.
- Plots: the colour button of a reference line without a colour of its own shows the colour the line is
  drawn in, and so does its legend entry.
- Linux: Paste from the ribbon or from a menu takes text copied in another application. Only Ctrl+V did.
- A function that calls itself without end gives a clear error instead of `StackOverflowError`, also when
  it is a program, which could hang the calculation.
- The Z transform of a power of `n` times an exponential, such as `n²·e^(a·n)`, no longer runs without
  end.
- The Z transform of an exponential divided by a sum, such as `e^(-a·n)/(b + c)`, is found.
- Symbolic: a keyword after `solve` with several solutions or after `coeffs`, such as
  `→[coeffs, x][factor]`, and the limit of a matrix work on each element. They stopped with an
  internal error.
- Import: two consecutive error traces of an `.xmcd` plot that use a range variable, such as `a[i]` and
  `b[i]`, become one error bar trace. They were imported as lines.
- Plots: the x field of the Traces tab changes the x of the selected trace only, so a trace added there
  can have its own x. It changed the x of every trace while they were the same.
- Import: a symbolic keyword and its variable kept in two slots of an `.xmcd`, such as `collect` and `z`,
  become one keyword, `→[collect, z]`. The variable was read as a keyword, and the region stopped with
  an error.
- Symbolic: a variable defined by a symbolic result with undefined names, such as
  `c := (a·x + b)² →[coeffs, x]`, can be used in the symbolic evaluations and functions below. It was an
  error that blocked them all. Only the regions that need a number show an error, with the reason.
- Symbolic: the names left in a symbolic result have their value where a number is needed. After
  `c := (K·z + 1)² →[syms, K][coeffs, z]` with `K := 3`, `c[1] =` is 6; `K` was undefined there.
- The product of two complex 1×1 matrices no longer conjugates the second one. `C·(z·I − A)⁻¹·B` of a
  first-order system gave the conjugate of its value.
- Import: a plot of an `.xmcd` with the imaginary unit in an exponent, such as `|F(e^(1j·ω·dt))|`, was empty:
  `1j` was read as the name of a variable.
- Import: a definition of an `.xmcd` with both an arrow and an equal sign, `b := e → … =`, was left out, and
  the formulas below used an older `b` if there was one.
- Import: two symbolic arrows in a row in an `.xmcd` become one evaluation with the keywords of both. The region
  was left out.
- Import: a trace of an `.xmcd` plot with a power of the vector on the x axis, such as `arg(F(e^(1j·ω·T)))`, is
  vectorized. It stopped with an error.
- Symbolic: `ztrans` without a variable uses `n`, and an expression without `n` is a constant: `K` gives
  `K·z/(z − 1)`. It took `K` as the variable, or stopped with an error when there were several names.
- A numeric derivative next to a pole that cancels, as in `(s+2)²·F(s)` close to `s = −2`, could be only
  rounding (5.5 instead of 4). Such a value is found out and replaced by an accurate one.
- After a worksheet is moved, an error shown from its stored results points to the region it depends on
  again.
- Plots: the position and the font size of the legend were not written to the worksheet file, so they
  were lost when it was opened again.
- Plots: the unit of a y axis was drawn with its parentheses at its sides instead of before and after
  it, and one of them could be cut; the letters that go below the line of a plot title or an x-axis
  title were cut too.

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

[Unreleased]: https://github.com/andrea993/Equavela/compare/v0.1.1-alpha.17...HEAD
[0.1.1-alpha.17]: https://github.com/andrea993/Equavela/compare/v0.1.1-alpha.16...v0.1.1-alpha.17
[0.1.1-alpha.16]: https://github.com/andrea993/Equavela/compare/v0.1.1-alpha.15...v0.1.1-alpha.16
[0.1.1-alpha.15]: https://github.com/andrea993/Equavela/compare/v0.1.1-alpha.14...v0.1.1-alpha.15
[0.1.1-alpha.14]: https://github.com/andrea993/Equavela/compare/v0.1.1-alpha.13...v0.1.1-alpha.14
[0.1.1-alpha.13]: https://github.com/andrea993/Equavela/compare/v0.1.1-alpha.12...v0.1.1-alpha.13
[0.1.1-alpha.12]: https://github.com/andrea993/Equavela/compare/v0.1.1-alpha.11...v0.1.1-alpha.12
[0.1.1-alpha.11]: https://github.com/andrea993/Equavela/releases/tag/v0.1.1-alpha.11
