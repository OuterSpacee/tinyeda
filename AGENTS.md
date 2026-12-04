# Working on this repository

Guide for coding agents (and people) changing tinyeda itself. To *use* tinyeda to design a board,
read [SKILL.md](SKILL.md) instead.

## Layout

| path | what |
|---|---|
| `src/parser.rs`, `src/elab.rs` | script -> statements -> `model::Design` (parts, nets, pins, rules) |
| `src/library.rs`, `src/pkg.rs`, `src/footprint.rs` | built-in part types, packages and footprints |
| `src/erc.rs`, `src/drc.rs` | electrical and design rule checks (codes E3xx/W3xx, E5xx/W5xx) |
| `src/schematic.rs`, `src/symbols.rs`, `src/schcheck.rs` | schematic placement, wiring and symbols; the drawing check (overlaps, wires through symbols) |
| `src/roles.rs` | what each support part is for (decoupling, regulator cap, crystal, pull-up, series); used by board and schematic placement |
| `src/board.rs`, `src/route.rs` | placement, grid router with rip-up, pours |
| `src/pcb.rs`, `src/draw.rs`, `src/raster.rs`, `src/font.rs` | drawings: one canvas model, SVG and PNG writers, Hershey font |
| `src/sim.rs` | MNA simulator (DC operating point, transient, AC sweep), waveform and Bode plots |
| `src/gerber.rs`, `src/fab.rs`, `src/kicad.rs`, `src/spice.rs` | output formats |
| `src/cli.rs` | every command, without I/O; `src/main.rs` does the file and stdio work |
| `src/mcp.rs` | MCP JSON-RPC handling, also without I/O |
| `wasm/` | C-ABI WebAssembly wrapper; `npm/` is the Node package around it |
| `examples/` | the 9 example designs; `tests/examples.rs` routes and checks all of them |
| `tools/verify_outputs.py` | loads Gerber, drill and KiCad output with independent parsers |
| `bench/bench.py` | timings, sizes, routing and DRC table used in the README |
| `bench/kicad_check.py` | needs KiCad: has `kicad-cli` load and check every example's board and schematic, compares KiCad's netlist, drill and position files with tinyeda's (writes `bench/kicad.md`) |

## Rules

- The library does no I/O and has one dependency (`miniz_oxide`). Keep it that way: no
  timestamps, no randomness, no hash-map iteration order in output. Output must be byte-identical
  between runs and between the native and WebAssembly builds.
- Every routed example must pass its own DRC (`cargo test --release` checks this).
- Errors need a code, a position and a concrete `fix:` line.
- `tinyeda spec` must stay at or under 600 tokens; update it when the language changes.
- Before finishing a change: `cargo fmt`, `cargo clippy --release --all-targets` (no warnings),
  `cargo test --release`; for output changes also run `bench/kicad_check.py` when KiCad is
  installed (it must exit 0: KiCad reports nothing on any example) and `tools/verify_outputs.py` on fresh
  `build` directories and look at the rendered PNGs.
