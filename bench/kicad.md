# tinyeda's output in KiCad

Written by `bench/kicad_check.py`. KiCad 10.0.8 (`kicad-cli`), tinyeda 0.1.0, 9 examples.
Each example is built with `tinyeda build`; KiCad then loads the board and the schematic from the build
directory, which is a KiCad project (project file, library tables, symbol and footprint library).

## KiCad's own checks

Design rule check with every severity reported, zones refilled by KiCad, and the schematic-to-board parity
test; electrical rule check on the schematic. Rules and severities are KiCad's defaults for a new project.

| Example | Parts | Tracks | Vias | DRC errors | DRC warnings | Unconnected | Parity issues | ERC errors | ERC warnings |
|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|
| 555-blinker | 9 | 34 | 6 | 0 | 0 | 0 | 0 | 0 | 0 |
| attiny85-node | 15 | 66 | 16 | 0 | 0 | 0 | 0 | 0 | 0 |
| h-bridge | 17 | 70 | 16 | 0 | 0 | 0 | 0 | 0 | 0 |
| i2c-sensor | 6 | 26 | 8 | 0 | 0 | 0 | 0 | 0 | 0 |
| led-matrix | 23 | 173 | 36 | 0 | 0 | 0 | 0 | 0 | 0 |
| mcu-breakout | 15 | 264 | 56 | 0 | 0 | 0 | 0 | 0 | 0 |
| regulator-3v3 | 7 | 12 | 4 | 0 | 0 | 0 | 0 | 0 | 0 |
| sallen-key | 7 | 24 | 4 | 0 | 0 | 0 | 0 | 0 | 0 |
| usbc-power | 10 | 28 | 7 | 0 | 0 | 0 | 0 | 0 | 0 |

9 of 9 examples load in KiCad; 9 of 9 pass both checks with nothing reported.

Checks that KiCad has switched off by default, and that are therefore not part of this: Assigned footprint doesn't match footprint filters; Footprint component type doesn't match footprint pads; Footprint doesn't match symbol's footprint filters; Footprint has no courtyard defined; Four connection points are joined together; Global label only appears once in the schematic; SPICE model issue; Track endpoint not centered on via; Tuning profile track geometries.

Reference designators: 109 of the 109 footprints have theirs on the silkscreen. tinyeda leaves a designator off
when no place is clear of pads, holes, other text and the board edge; it is then on the fabrication layer only.

## Damaged copies: KiCad has to object

Copies of `attiny85-node` with one thing changed by this script. They show that the checks above look at
what they are said to look at.

| Change | KiCad must report | KiCad reports | As expected |
|---|---|---|---|
| one track segment deleted from the board | an unconnected item | 0 DRC errors, 1 unconnected, 0 parity issues, 0 ERC errors | yes |
| one track added straight across the board | a design rule error | 8 DRC errors, 0 unconnected, 0 parity issues, 0 ERC errors | yes |
| one pad put on another net | a schematic parity issue | 2 DRC errors, 1 unconnected, 1 parity issues, 0 ERC errors | yes |
| one net label renamed in the schematic | a schematic parity issue | 0 DRC errors, 0 unconnected, 1 parity issues, 1 ERC errors | yes |
| one no-connect mark deleted from the schematic | an electrical rule error | 0 DRC errors, 0 unconnected, 0 parity issues, 1 ERC errors | yes |

## The same design in both programs

- Netlist: KiCad's netlist of the schematic against `tinyeda netlist`, net by net, pin by pin (simulation
  sources, which are not on the board, left out).
- Holes: KiCad's drill files of the board against tinyeda's, position and diameter to 2 µm.
- Positions: KiCad's position file against tinyeda's pick-and-place file, position to 2 µm and rotation.
- Statistics: board width and height, number of vias and of footprints, from KiCad's board statistics.

| Example | Nets | Pins | Nets that differ | Holes | Holes that differ | Parts in both position files | Positions that differ | Board size, vias, footprints |
|---|--:|--:|--:|--:|--:|--:|--:|---|
| 555-blinker | 7 | 24 | 0 | 8 | 0 | 9 | 0 | 40 x 30 mm, 6, same |
| attiny85-node | 10 | 40 | 0 | 28 | 0 | 15 | 0 | 40 x 30 mm, 16, same |
| h-bridge | 10 | 41 | 0 | 25 | 0 | 17 | 0 | 46 x 34 mm, 16, same |
| i2c-sensor | 5 | 21 | 0 | 13 | 0 | 6 | 0 | 24 x 20 mm, 8, same |
| led-matrix | 17 | 62 | 0 | 41 | 0 | 23 | 0 | 44 x 34 mm, 36, same |
| mcu-breakout | 27 | 76 | 0 | 84 | 0 | 15 | 0 | 52 x 36 mm, 56, same |
| regulator-3v3 | 4 | 15 | 0 | 8 | 0 | 7 | 0 | 30 x 22 mm, 4, same |
| sallen-key | 6 | 19 | 0 | 8 | 0 | 7 | 0 | 34 x 24 mm, 4, same |
| usbc-power | 5 | 19 | 0 | 15 | 0 | 8 | 0 | 32 x 24 mm, 7, same |

Totals: 91 nets with 317 pins, 0 different; 230 holes, 0 different; 107 part positions, 0 different.

## Speed and size

Median of 5 runs, whole process each. The two columns are different jobs: tinyeda starts from the script and
places the parts, routes the board, checks it and writes every output file; KiCad only loads the finished
board, refills the zones and checks it. KiCad has no command that places and routes a board.

| Example | `tinyeda build` (script to all files) | `kicad-cli pcb drc` (check of the finished board) |
|---|--:|--:|
| 555-blinker | 495 ms | 2,228 ms |
| attiny85-node | 864 ms | 2,198 ms |
| h-bridge | 1,125 ms | 2,060 ms |
| i2c-sensor | 197 ms | 1,965 ms |
| led-matrix | 1,502 ms | 2,040 ms |
| mcu-breakout | 1,979 ms | 1,840 ms |
| regulator-3v3 | 227 ms | 1,764 ms |
| sallen-key | 368 ms | 1,868 ms |
| usbc-power | 295 ms | 1,911 ms |

| Size on disk | Bytes | Files |
|---|--:|--:|
| `tinyeda.exe` | 1,261,056 | 1 |
| KiCad install folder | 4,798,818,193 | 30,750 |
