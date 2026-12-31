# Equavela

Equavela is an open-source scientific worksheet for Windows and Linux.

Website: [equavela.org](https://equavela.org)

It brings live mathematics, explanatory text, physical units, matrices, and visualizations together on clean, paginated worksheets. Results recalculate automatically as you edit, and print/PDF output matches the screen exactly.

## Screenshots

| Symbolic analysis & multi-trace plots | Units, complex numbers & Bode plots |
|---|---|
| ![Fourier series and the Gibbs phenomenon](https://equavela.org/assets/shots/fourier-gibbs-1.webp) | ![Frequency response of an RC filter](https://equavela.org/assets/shots/rc-filter-2.webp) |

| Programs & symbolic derivatives | Projects & Julia blocks |
|---|---|
| ![Newton's method as a program](https://equavela.org/assets/shots/newton-method-1.webp) | ![Predator-prey model with Julia block and phase portrait](https://equavela.org/assets/shots/lotka-volterra-2.webp) |

| Automatic differentiation & linearization | Differential equations & energy |
|---|---|
| ![A pendulum linearized with three Jacobians: nonlinear against linear motion](https://equavela.org/assets/shots/linearization-3.webp) | ![Runge-Kutta solution of a damped oscillator with its energy](https://equavela.org/assets/shots/damped-oscillator-2.webp) |

## Features

- **Live Calculations & Symbolic Math:** Write formulas in standard mathematical notation. Numerical evaluation is powered by Julia, and symbolic manipulation is backed by SymPy.
- **Units & Dimensional Analysis:** Seamless integration of physical units with automatic conversion and dimensional consistency checks.
- **Vectors, Matrices & Algorithms:** Full linear algebra support, user-defined functions, and structured algorithmic constructs (loops, conditionals).
- **Interactive Visualizations:** 2D Cartesian plots (Plotly.js) embedded directly in the worksheet alongside your calculations.
- **Readable Open Format:** Worksheets are stored as human-readable YAML documents (`.eqv`) with mathematical expressions in linear notation.
- **Legacy Interoperability:** Import capability for legacy scientific worksheet formats.
- **WYSIWYG Layout:** Precision paginated layout ensuring what you see on screen is identical to the printed or exported PDF document.

## Architecture

- **Core Engine (`equavela-core`):** Written in Rust. Handles document data structures, AST parsing, dependency graphs, reactive recalculation scheduling, and code generation.
- **User Interface (`app`):** Desktop shell built with Tauri 2, React, and TypeScript. Provides the math editor, ribbon navigation, and plotting canvas.
- **Numerical Kernel (`kernel/EqRuntime`):** Native Julia runtime delivering high-performance numerical operations and worksheet semantics.
- **Symbolics Kernel:** SymPy integrated via PythonCall for algebraic simplification, calculus, and exact equation solving.

## Getting Started

### Prerequisites

- **Rust:** Stable toolchain (`rustup`)
- **Node.js:** LTS with `pnpm`
- **Julia:** Version 1.13 or later (via [juliaup](https://github.com/JuliaLang/juliaup))

### Building from Source

```bash
# Clone the repository with the user manual (submodule docs/manual)
git clone --recurse-submodules https://github.com/andrea993/Equavela.git
cd Equavela

# Install frontend dependencies
pnpm --dir app install

# Run the desktop app in development mode
pnpm --dir app tauri dev
```

### Running Tests

```bash
# Run Rust workspace tests (they need the built frontend: pnpm --dir app build)
cargo test --workspace -- --test-threads=2

# Run frontend tests
pnpm --dir app test

# Run Julia runtime tests
julia --project=kernel/EqRuntime -e "using Pkg; Pkg.test()"
```

See [CONTRIBUTING.md](CONTRIBUTING.md) for the full setup, the test commands, the code style and how to propose a change. Notable changes are listed in [CHANGELOG.md](CHANGELOG.md).

## Security

A worksheet can contain Julia code. A worksheet file you did not make opens **untrusted**: its Julia code does not run, and the built-in functions that write files (`WRITEPRN`, `WRITECSV` and the others) are blocked, until you trust it. Equavela asks the first time you press play on a Julia block, or when you choose **Trust this worksheet…** in the command palette. Trust is remembered for that file and can be withdrawn with **Stop trusting this worksheet**.

Trust is not a sandbox: a trusted worksheet's Julia code runs with your permissions and can read and write your files, use the network and install packages. Mathematics without Julia calculates in untrusted worksheets too, and the built-in functions that read files (`READPRN`, `READCSV` and the others) can still read your files without trust. Details, and how to report a vulnerability privately, are in [SECURITY.md](SECURITY.md).

## License

Equavela is licensed under the [Mozilla Public License 2.0 (MPL-2.0)](LICENSE).

## File import

Equavela can import .mcdx, .xmcd and .mcd worksheets. Import is provided for interoperability only: source files are opened read-only, and some content may not be converted. The importers were developed by examining worksheet files. No third-party program was decompiled or disassembled, and no third-party source code was used.

## Trademarks

Mathcad® is a registered trademark of PTC Inc. Equavela is an independent open-source project and is not affiliated with, endorsed by, or sponsored by PTC Inc.
