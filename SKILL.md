---
name: tinyeda
description: Design small electronic circuits and 2-layer PCBs from a text script with the tinyeda CLI or MCP server - electrical rule check, schematic, simulation, autorouted board with DRC, Gerbers, drill, BOM, pick-and-place, KiCad and SPICE files. Use when asked to design, check, simulate, lay out or produce fabrication files for a circuit board.
---

# Designing a board with tinyeda

tinyeda turns a `.eda` circuit script into checked, routed, manufacturable output. You write the
script; tinyeda does placement, routing, checks and file generation.

## Workflow

1. Run `tinyeda spec` (or the MCP `spec` tool) once and keep it in mind. It is the whole language.
   For the pins of a part, `tinyeda parts NE555` (MCP: `spec` with `part`).
2. Write the script. Declare every part, connect every pin (or mark it `nc`), give the board a
   size (`board 40x30 corner=1`) or `board auto`, and declare supply nets with `net VCC volt=5`.
3. `tinyeda check design.eda` and fix every error. Each one gives `file:line:col`, a code and a
   `fix:` line; apply the fix literally when it fits. Treat warnings as questions to answer:
   a missing decoupling capacitor or pull-up is usually a real mistake.
4. Look at the result: `tinyeda schematic design.eda -o sch.png` and
   `tinyeda board design.eda -o board.png`, then read the PNGs. Check the summary line:
   `N/N connections routed` and `DRC: 0 errors`.
5. If routing is incomplete or DRC fails: make the board larger, add `place` hints
   (`place J1 edge left`, `place C1 near U1.VCC`), or reduce per-net widths. Re-run.
6. If the script has `sim op` / `sim tran ...` / `sim ac ...` with `probe` lines:
   `tinyeda sim design.eda` (add `-o wave.png` for waveforms; an AC sweep also writes
   `wave-ac.png`, a Bode plot, and reports the -3 dB frequency) and compare with what the
   circuit should do. `sim ac` needs `ac=1` on the input source.
7. `tinyeda build design.eda -o out` writes everything plus `out/report.txt`.
8. Tell the user the board needs human review before ordering (footprints vs. the parts they
   buy, pick-and-place rotations, current and thermal limits).

## Rules that avoid most errors

- Chains connect left pin to the left net: `VCC ~ R1 ~ LED1 ~ GND`. Diodes and LEDs are
  `(A, K)`, so the anode faces the left. Polarized caps are `(+, -)`.
- Name pins explicitly for anything with more than two pins: `U1.OUT ~ R2.1`.
- Use commas for parallel parts: `VCC ~ C1, C2, U1.VCC ~ GND`.
- Simulation sources `V(...)`/`I(...)` are not placed on the board; mechanical holes are not in
  the BOM.
- `--json` on `check`, `drc`, `sim` and `netlist` gives machine-readable output.

## MCP

`tinyeda mcp` serves five tools over stdio: `spec`, `check`, `render` (view: schematic, board,
layers; returns a PNG), `simulate`, `build` (needs `out_dir`). Pass the circuit as `source` (the
script text) or `path`.
