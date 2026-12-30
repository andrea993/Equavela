# Security

## Worksheets that run Julia code

A worksheet can run Julia code: a Julia block, a name that a Julia block or module defines
(`julia.f`), or a call of a function of a Julia package (`Pkg::f(...)`). Equavela treats a worksheet
file that you did not make as untrusted until you say otherwise.

- **Untrusted until you trust it.** A worksheet file opens untrusted unless you trusted it before.
  Its Julia blocks are drawn stopped, every region that runs or calls Julia is not evaluated, no
  Julia package is imported or installed and no environment is changed. There is no prompt when the
  file opens.
- **Trusting.** Pressing play on a Julia block of an untrusted worksheet asks "Trust this
  worksheet?". Only **Trust and play** trusts it. A worksheet you create is trusted, and so is a
  trusted worksheet saved under a new name.
- **Remembered per file.** Trust is remembered for the file's path, for your user only, and is never
  stored in the worksheet itself. **Stop trusting this worksheet** in the command palette withdraws
  it. A changed file at the same path stays trusted.
- **Projects.** The Julia code of a referenced project needs trust of its own.

### Trust is not a sandbox

Trusting a worksheet lets its Julia code run in the Julia kernel with **your** permissions: it can
read, change and delete your files, use the network, start programs and install Julia packages.
Equavela does not isolate it. Trust only worksheets whose code you have read or whose author you
trust, as you would before running a script.

### What runs without trust

Mathematics with no Julia in it is calculated in an untrusted worksheet too. This includes the
built-in file functions (`READPRN`, `WRITEPRN`, `READCSV`, `WRITECSV` and the others in the File
access group of the manual), which read and write files with your permissions, at a path relative
to the worksheet or at an absolute path. Look at what an untrusted worksheet reads and writes before
you let it calculate.

### Other content

- SVG images are sanitized when they are added (scripts, event handlers and external references are
  removed) and are drawn only as images, never as part of the page.
- Text, plot labels and imported content are shown as text, never interpreted as HTML.
- Importing `.mcdx`, `.xmcd` and `.mcd` worksheets only reads the source file. Hyperlinks, OLE
  objects and components are not imported.
- The application pages run under a content security policy that allows only Equavela's own scripts
  and no remote content.
- The Julia kernel is a local process. It talks to Equavela over its standard streams or, when it runs
  beside a terminal, over a socket that Equavela opens on the loopback interface for it,
  authenticated with a random token for each kernel start.

## Supported versions

Equavela is in alpha. Security fixes go into the next release; only the latest release is supported.

## Reporting a vulnerability

Report a vulnerability privately through GitHub's private vulnerability reporting: open the
[Security tab](https://github.com/andrea993/Equavela/security) of the repository and choose
**Report a vulnerability**. Do not open a public issue for a security problem.

Please include the Equavela version, the operating system, the steps or a worksheet that shows the
problem, and what an attacker could do with it.
