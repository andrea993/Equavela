# Contributing to Equavela

Thank you for your interest in Equavela. This guide covers setting up a development environment,
running the tests, the code style and how to propose a change.

## Reporting a problem

Report bugs and ask for features in [GitHub Issues](https://github.com/andrea993/Equavela/issues).
A good report names the Equavela version, the operating system and the steps that show the problem;
attach a small worksheet (`.eqv`) when it helps. Report security problems privately instead, as
described in [SECURITY.md](SECURITY.md).

## Setting up

Windows and Linux are equally supported. You need:

- **Rust**, the stable toolchain through `rustup` (`rust-toolchain.toml` selects it, with `clippy`
  and `rustfmt`);
- **Node.js** LTS with **pnpm**;
- **Julia** 1.13 or later, through [juliaup](https://github.com/JuliaLang/juliaup).

On Windows, `scripts/setup.ps1` checks the toolchain (including the MSVC host). On Linux, install the
system libraries Tauri needs; on Debian and Ubuntu these are the ones the CI installs:

```bash
sudo apt-get install -y --no-install-recommends build-essential pkg-config libwebkit2gtk-4.1-dev libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev
```

Clone the repository with the user manual, which is a submodule:

```bash
git clone --recurse-submodules https://github.com/andrea993/Equavela.git
cd Equavela
```

Install the frontend dependencies and the Julia environments of the kernel. The first run of the
symbolic engine resolves its Python environment (SymPy), which needs the network once:

```bash
pnpm --dir app install
julia --project=kernel/EqRuntime -e "using Pkg; Pkg.instantiate()"
julia --project=kernel/EquavelaKernel -e "using Pkg; Pkg.instantiate(); Pkg.precompile()"
```

Run the desktop app in development mode:

```bash
pnpm --dir app tauri dev
```

## Running the tests

The Rust crates need the built frontend, and some of their tests start a real Julia kernel:

```bash
pnpm --dir app build
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace -- --test-threads=2
```

Frontend:

```bash
pnpm --dir app typecheck
pnpm --dir app test
```

Julia:

```bash
julia --project=kernel/EqRuntime -e "using Pkg; Pkg.test()"
julia --project=kernel/EquavelaKernel -e "using Pkg; Pkg.test()"
```

A cold `Pkg.test` takes about a minute per suite. While you work, keep a warm test server running
and send the suites to it:

```bash
julia scripts/julia-test.jl --serve
```

```bash
julia --startup-file=no scripts/julia-test.jl --remote all
```

After a change to the function, command, keyboard or unit catalogues, check that the manual still
documents every built-in:

```bash
node docs/manual/build.mjs --check
```

On Linux, the print and PDF path is checked in the real app with:

```bash
cargo build -p equavela-app --features e2e-print,tauri/custom-protocol
```

```bash
node app/scripts/e2e-linux-print.mjs
```

## Code style

- **English** everywhere: identifiers, comments, messages, documentation and commit messages.
- Rust is formatted with `rustfmt` and must pass `clippy` with no warnings; TypeScript must pass
  `tsc` with no errors.
- Comments explain what the code does and why, in terms of Equavela's behaviour. They do not cite
  issues, pull requests or people.
- Match the surrounding code: its naming, its comment density and its idioms.
- **Both platforms.** A change to processes, terminals, sockets, paths, keyboard input or the Julia
  environment needs a Linux and a Windows path; do not add a Windows-only implementation.
- **What you see is what you print.** Anything that renders must look the same on screen and in the
  PDF: layout is in points and the fonts are bundled.
- Worksheet semantics live in the Julia runtime (`kernel/EqRuntime`), never inline in generated code.
- Operators that mean different things never share a glyph (definition `:=`, global definition `≡`,
  evaluation `=`, symbolic `→`, Boolean equality, local assignment `←`).
- Keyboard shortcuts come from the per-layout tables (US and Italian).
- Add or update tests with every change of behaviour.

## Proposing a change

1. Open an issue first for anything larger than a small fix, so the approach can be agreed.
2. Keep a pull request to one change, with tests, and describe what it changes and how you checked
   it.
3. The CI runs the Rust, Julia and frontend jobs on Windows and Linux; all of them must pass.
4. Do not commit generated files or large binaries; worksheet test fixtures stay small.
