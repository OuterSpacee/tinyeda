<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/brand/wordmark-on-dark.svg">
    <img src="docs/brand/wordmark-on-light.svg" alt="tinyeda" height="52">
  </picture>
</h1>

<p align="center"><b>Headless circuit design for scripts and agents</b></p>

<p align="center">
  <a href="https://www.npmjs.com/package/tinyeda"><img src="https://img.shields.io/npm/v/tinyeda?label=npm&color=3FB26F" alt="npm version"></a>
  <a href="https://crates.io/crates/tinyeda"><img src="https://img.shields.io/crates/v/tinyeda?label=crates.io&color=3FB26F" alt="crates.io version"></a>
  <a href="https://github.com/OuterSpacee/tinyeda/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/OuterSpacee/tinyeda/ci.yml?branch=main&label=CI" alt="CI status"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/licence-Apache--2.0-8b949e" alt="Licence: Apache-2.0"></a>
</p>

<p align="center">
  <a href="https://synvor.com/open-source/tinyeda">Documentation</a> ·
  <a href="#quickstart">Quickstart</a> ·
  <a href="#for-ai-agents">For AI agents</a> ·
  <a href="#examples">Examples</a> ·
  <a href="#benchmarks">Benchmarks</a>
</p>

Write a circuit as a short text script; get an electrical rule check, a schematic, a simulation,
a placed and routed 2-layer board that passes its own design rule check, and the files a board
house asks for. One 1.2 MB binary, a WebAssembly build and an MCP server. Pure Rust, one
dependency (miniz_oxide, for PNG), no network, byte-identical output on every run.

<p align="center">
  <img src="docs/img/555-schematic.png" width="49%" alt="schematic drawn by tinyeda from examples/555-blinker.eda">
  <img src="docs/img/555-board.png" width="44%" alt="routed board drawn by tinyeda from the same script">
</p>

Both pictures above come from the 37-line script in [`examples/555-blinker.eda`](examples/555-blinker.eda)
with `tinyeda build examples/555-blinker.eda -o out`.

| measured on the 9 examples | result |
|---|---|
| connections routed | **244 / 244** (every example, no manual routing) |
| DRC on the routed boards | **0 errors, 0 warnings** (power tracks keep their requested width) |
| decoupling capacitor pad to the IC supply pin it serves | **2.2 mm to 2.9 mm** (8 capacitors; 50 support parts measured by `cargo test --test placement`) |
| schematic drawing check (text overlaps, wires through symbols or leads) | **0 problems** on every example |
| opened in KiCad 10 ([bench/kicad.md](bench/kicad.md)) | all 9 boards and schematics load; KiCad's design rule check, electrical rule check and schematic-to-board comparison report **nothing**: 0 errors, 0 warnings, 0 unconnected pads |
| KiCad's own netlist, drill and position files against tinyeda's | 91 nets with 317 pins, 230 holes, 107 part positions: **no difference** |
| independent parsers that read every Gerber, drill and KiCad file | gerbonara, pygerber, kiutils, sexpdata: **all 9 boards pass** |
| simulator vs. closed-form answers | RC and RL steps **0.005 %**, LC ring frequency **0.015 %**, 555 period **0.3 %**, Sallen-Key AC sweep **0.0002 dB / 0.0003°** |
| full build (schematic, board, Gerbers, drill, BOM, PnP, KiCad project, SPICE) | **0.19 s to 1.9 s** per example; KiCad needs 1.8 s to 1.9 s to load and check one finished board |
| `tinyeda spec` (the whole language, for an agent's context) | **598 tokens** |
| release binary / WebAssembly module | **1232 KiB / 1105 KiB** (a KiCad 10 install: 4.8 GB in 30,750 files) |

Numbers from `python bench/bench.py`, `python bench/kicad_check.py` and `python bench/sim_accuracy.py` on Windows 11, x86-64;
full table in [Benchmarks](#benchmarks).

> **Boards from tinyeda need human review before you order them.** It is an automatic flow:
> check footprints against the parts you buy, the rotations in the pick-and-place file, current
> and thermal needs, and the Gerbers in a viewer. The `build` report says the same.

## Quickstart

```sh
npm install -g tinyeda        # WebAssembly build, Node 18 or newer; or run it once with `npx tinyeda ...`
# or the native binary, built on your machine from crates.io (needs Rust):
cargo install tinyeda
```

Both give the same commands and the same output.

```text
# blinky.eda
title "LED on a header"
board 24x16

J1 = Header(1x2)
J1.1 ~ VCC
J1.2 ~ GND
R1 = R(330)
D1 = LED(green)
VCC ~ R1 ~ D1 ~ GND
C1 = C(100n)
VCC ~ C1 ~ GND
```

```sh
tinyeda check blinky.eda                 # parse + ERC, errors as file:line:col with a fix hint
tinyeda schematic blinky.eda -o sch.svg  # or .png
tinyeda board blinky.eda -o board.png    # place, route, DRC, draw
tinyeda build blinky.eda -o out          # everything below, plus report.txt
```

`build` writes:

| file | what |
|---|---|
| `NAME-schematic.svg/.png` | schematic |
| `NAME-board.svg/.png`, `NAME-layers.png` | board, realistic and per-layer views |
| `gerber/NAME-{F_Cu,B_Cu,F_Mask,B_Mask,F_Paste,F_Silkscreen,Edge_Cuts}.gbr` | Gerber X2 (RS-274X with attributes) |
| `gerber/NAME-{PTH,NPTH}.drl` | Excellon drill files |
| `NAME-bom.csv`, `NAME-pnp.csv` | bill of materials, pick-and-place |
| `NAME.kicad_pcb`, `NAME.kicad_sch` | KiCad board and schematic (KiCad 7 file format) |
| `NAME.kicad_pro`, `sym-lib-table`, `fp-lib-table`, `tinyeda.kicad_sym`, `tinyeda.pretty/` | what makes the folder a KiCad project: the symbols and footprints the two files use, as a library of the project |
| `NAME.cir` | SPICE netlist (written for ngspice syntax) |
| `NAME-sim.csv/.png` | simulation, when the script has a `sim` statement (a second analysis goes to `NAME-sim-ac.csv/.png`, and so on) |
| `report.txt` | ERC, board summary, DRC list, simulation summary |

### Pick-and-place convention

`NAME-pnp.csv` starts with `#` comment lines that state the convention, then the CSV header
`Designator,Value,Package,Mid X,Mid Y,Rotation,Layer,Type`:

- **Origin**: the bottom-left corner of the board outline, X to the right, Y up, in mm; the same
  frame as the Gerber and drill files. All parts are on the top side.
- **Mid X, Mid Y**: the centre of the footprint.
- **Rotation**: degrees counter-clockwise, seen from the top. 0 is the footprint as tinyeda draws
  it: two-pad chips (0402 to 1206, SOD-123, SMA) with pad 1 on the left; SOIC, TSSOP, SOT-23,
  SOT-223, QFN and QFP with pin 1 at the top of the left pad column; headers and screw terminals with pin 1 at the top.
- Assemblers have their own zero orientations; compare the first order with their placement
  preview. If an upload form does not accept the `#` lines, delete them.

Errors look like this (two separate mistakes):

```text
blinky.eda:7:7: error E010: this '(' is never closed (reading went on to line 8)
  fix: add ')' at the end of line 7
blinky.eda:9:1: error E194: unknown part 'Q7'
  fix: declare the part before connecting its pins, e.g. U1 = NE555()
```

## The language

Parts are declared with a type, value and optional package; `~` connects nets, pins and two-pin
parts in a chain. Values take engineering notation and arithmetic, so a design can be computed:

```text
let f0 = 1k
let c = 10n
let r = e24(1 / (2 * pi * f0 * c * sqrt(2)))   # nearest E24 value: 11k

U1 = Opamp(MCP6001, SOT-23-5)
R1 = R(r)
R2 = R(r)
C1 = C(2 * c)
C2 = C(c)
IN ~ R1 ~ N1 ~ R2 ~ U1.IN+
N1 ~ C1 ~ OUT
U1.IN+ ~ C2 ~ GND
U1.IN- ~ OUT ~ U1.OUT
```

Built-in parts: R, C, polarized C, L, diode/zener, LED, NPN/PNP, N/P MOSFET, crystal, button,
op-amp, LM358, NE555, LDO, ATtiny85, ATmega328P, 74HC595, pin headers, screw terminals, USB-C
receptacle, barrel jack, mounting holes; any other chip is one line:
`U2 = IC(SOIC-8, pins="VCC/p GND/p SDA/io SCL/i INT/o? NC/nc")`. 26 package families
(0402 to 1206, SOT-23/223, SOD-123, SMA, SOIC, TSSOP, QFN, TQFP, LQFP, DIP, headers, TO-220,
USB-C, ...). There are buses (`D[0..7] ~ U1.PB[0..7]`), part arrays (`R[1..8] = R(330)`) and
modules with parameters. `tinyeda spec` prints the whole reference in 598 tokens; `tinyeda parts`
lists the parts and `tinyeda parts NE555` the pins of one.

Board statements: `board 50x30 corner=1` (or `board auto`), `rules track=0.25 clearance=0.2 ...`,
per-net `net VBUS width=0.6 clearance=0.3`, placement hints (`place U1 at 20 15 rot 90`,
`place C1 near U1.VCC`, `place J1 edge left`) and `pour GND`.

## What it checks

**ERC** (before anything is drawn): unconnected pins, outputs driving the same net, power pins on
a net nothing drives, ICs and regulators without a decoupling or output capacitor, single-pin
nets, LEDs without a current limit, I2C lines without pull-ups, missing or out-of-range values,
shorted two-pin parts, reversed polarized capacitors, a regulator fed below its output, and net
voltage conflicts; the parser adds unknown parts and pins. Each finding has a code, line,
column and a concrete fix.

**DRC** (on the routed board): copper clearance and shorts with per-net clearances, track width,
via drill and annular ring, hole spacing, copper and pour to board edge, clearance to mounting
holes, courtyards past the edge or overlapping, and every net checked for continuity through
tracks, vias and pours. A wide net may neck down only within 0.8 mm of its own pads (to leave a
fine-pitch pad row); anywhere else a narrower track is reported as W520. The router rips up and
reroutes blocking nets when a connection does not fit. The test suite routes every example and
fails if its DRC is not clean.

**Placement** follows the usual layout rules: decoupling capacitors next to the supply pin they
serve (one per pin where the design has them), regulator input and output capacitors next to the
regulator, the crystal and its load capacitors next to the MCU oscillator pins, pull-ups and series
resistors next to the pin or part they belong to, and connectors on a board edge facing out.
`cargo test --test placement` measures these distances on every example.

**Schematic drawing check**: every schematic is checked for overlapping text (references, values,
pin names, net labels, power flags), text on symbols or wires, wires through a symbol or along
another part's lead, wires of different nets touching, and symbols overlapping. The count is
printed by `tinyeda schematic` and must be zero on every example in the test suite. ICs are drawn
with their support parts grouped around them.

## Simulation

`sim op`, `sim tran` and `sim ac` run a modified-nodal-analysis simulator built in
(Newton-Raphson, trapezoidal integration, gmin and source stepping). Models: R, C, L, V and I
sources (DC, pulse, sine), Shockley diode with zener breakdown, LED, Ebers-Moll BJT, square-law
MOSFET, op-amp with rail limits, LDO with dropout, and a behavioural NE555. `probe` picks the
signals; a script may have several `sim` statements and each one is run.

`sim ac 10 100k points=20` sweeps from 10 Hz to 100 kHz, 20 points per decade, around the DC
operating point (non-linear parts are linearised there). The input is every source with an `ac=`
amplitude, e.g. `V2 = V(sin="2.5 1 1k", ac=1)`. The result is magnitude in dB and phase in degrees
per probe (CSV columns `V(OUT) dB`, `V(OUT) deg`), a Bode plot, and in the report the -3 dB
frequency and the phase there.

<p align="center">
  <img src="docs/img/555-sim.png" width="49%" alt="555 timing capacitor and output waveforms">
  <img src="docs/img/sallen-key-sim.png" width="49%" alt="Sallen-Key filter input and output">
</p>
<p align="center">
  <img src="docs/img/sallen-key-ac.png" width="60%" alt="Bode plot of the Sallen-Key filter: -3 dB at 1.02 kHz, -90 degrees">
</p>

Each model is tested against a closed-form answer (`cargo test sim::`): the 555 period against
0.693 (RA + 2 RB) C, the RC and RL steps against the exponential, the LC ring frequency against
1 / (2 pi sqrt(LC)), and the Sallen-Key example's steady-state amplitude against its transfer
function (0.72303 V simulated, 0.72305 V calculated). The AC sweep is checked point by point
against 1 / (1 + jwRC), jwL / (R + jwL) and the Sallen-Key transfer function
1 / (1 - w²R1R2C1C2 + jwC2(R1 + R2)): over the example's 81 points the largest difference is
0.00017 dB and 0.00029°, and the -3 dB point lands at 1.02 kHz with -89.8° (f0 = 1.023 kHz).
For anything the built-in models do not cover, `export --format spice` writes a netlist for
ngspice (`.ac dec` and `AC` source amplitudes included).

## For AI agents

tinyeda is built to be driven by a language model: a short spec, text in, text out, precise errors.

- **MCP server**: `tinyeda mcp` (or `npx tinyeda mcp`) speaks the Model Context Protocol on stdio
  with five tools: `spec`, `check`, `render` (schematic or board as PNG plus summary),
  `simulate` (values, or waveforms and Bode plots as PNG) and `build` (writes everything to a folder). Each
  takes the circuit as `source` text or a `path`.

  ```json
  { "mcpServers": { "tinyeda": { "command": "tinyeda", "args": ["mcp"] } } }
  ```

- **CLI with JSON**: `check`, `drc`, `sim` and `netlist` take `--json`; diagnostics carry
  `severity`, `code`, `line`, `col`, `message` and `fix`. `inspect` prints a compact one-line-per-part
  description an agent can read back.
- **Skill / instructions**: [`SKILL.md`](SKILL.md) is a ready-made skill for agents that load
  them, [`AGENTS.md`](AGENTS.md) is the guide for working on this repository, and
  [`llms.txt`](llms.txt) is the index for crawlers.

The loop that works: read `spec`, write the script, `check` until clean, `render` the schematic
and the board and look at them, `simulate` if there is a `sim` line, then `build`.

## npm / WebAssembly

```sh
npx tinyeda board design.eda -o board.svg     # CLI, identical output to the native binary
```

```js
const te = require('tinyeda');
const src = fs.readFileSync('design.eda', 'utf8');
te.check(src);          // { ok, parts, nets, diagnostics: [...] }
te.boardSvg(src);       // SVG text of the placed and routed board
te.build(src, 'out');   // { code, stdout, files: [{ path, data: Buffer }, ...] }
```

The package is the 1105 KiB WebAssembly module plus a small Node wrapper; it has no dependencies
and no install scripts. The module exports a plain C ABI (`te_alloc`, `te_run`, `te_mcp`, ...), so
browsers and other runtimes can load it the same way. Built with `tools/build-wasm.sh` (only the
`wasm32-unknown-unknown` Rust target is needed). The WebAssembly build produces byte-identical
files to the native binary on the examples.

## Examples

| example | what it shows |
|---|---|
| [`555-blinker`](examples/555-blinker.eda) | NE555 astable, computed timing, transient simulation |
| [`attiny85-node`](examples/attiny85-node.eda) | USB-C in, 3.3 V LDO, ATtiny85 with LED, button and an I2C header |
| [`h-bridge`](examples/h-bridge.eda) | discrete P/N MOSFET bridge with NPN level shifters, 0.8 mm power nets |
| [`i2c-sensor`](examples/i2c-sensor.eda) | custom `IC(...)` part, I2C pull-ups, ERC on bus lines |
| [`led-matrix`](examples/led-matrix.eda) | 74HC595 driving a 4x4 LED matrix, buses and part arrays |
| [`mcu-breakout`](examples/mcu-breakout.eda) | ATmega328P in TQFP-32, crystal, ISP header, 53 connections |
| [`regulator-3v3`](examples/regulator-3v3.eda) | LDO board, DC operating point with a load |
| [`sallen-key`](examples/sallen-key.eda) | filter computed from f0 and C with `e24()`, sine simulation and AC sweep |
| [`usbc-power`](examples/usbc-power.eda) | USB-C receptacle with CC pull-downs, wide VBUS |

<p align="center">
  <img src="docs/img/attiny-schematic.png" width="62%" alt="schematic of the ATtiny85 node: USB-C, LDO, MCU with its decoupling capacitor, LED, button, I2C header">
  <img src="docs/img/attiny-board.png" width="34%" alt="the ATtiny85 node routed on 40 x 30 mm">
</p>
<p align="center">
  <img src="docs/img/mcu-board.png" width="49%" alt="ATmega328P breakout board, routed">
  <img src="docs/img/mcu-layers.png" width="49%" alt="the same board, top and bottom layers">
</p>

## Benchmarks

`python bench/bench.py --runs 9` (release build, Windows 11, x86-64, median wall-clock time
including process start):

| example | parts | check | schematic | board (place+route+DRC) | sim | full build | routed | vias | DRC errors | DRC warnings |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 555-blinker | 10 | 6 ms | 16 ms | 265 ms | 10 ms | 493 ms | 17/17 | 6 | 0 | 0 |
| attiny85-node | 15 | 6 ms | 31 ms | 382 ms | - | 605 ms | 38/38 | 16 | 0 | 0 |
| h-bridge | 21 | 6 ms | 23 ms | 584 ms | 10 ms | 945 ms | 31/31 | 16 | 0 | 0 |
| i2c-sensor | 6 | 6 ms | 11 ms | 88 ms | - | 192 ms | 16/16 | 8 | 0 | 0 |
| led-matrix | 23 | 8 ms | 14 ms | 1193 ms | - | 1458 ms | 45/45 | 36 | 0 | 0 |
| mcu-breakout | 15 | 6 ms | 41 ms | 1514 ms | - | 1856 ms | 53/53 | 56 | 0 | 0 |
| regulator-3v3 | 9 | 6 ms | 12 ms | 104 ms | 6 ms | 223 ms | 12/12 | 4 | 0 | 0 |
| sallen-key | 9 | 6 ms | 21 ms | 143 ms | 11 ms | 361 ms | 13/13 | 4 | 0 | 0 |
| usbc-power | 10 | 6 ms | 13 ms | 141 ms | - | 264 ms | 19/19 | 7 | 0 | 0 |

No W520 warnings: every power track keeps its requested width, necking down only next to its own
pads where a fine-pitch row leaves no room (`mcu-breakout` routes at its 52 x 36 mm outline).

Output checks: `python tools/verify_outputs.py out/build/*` loads every Gerber and drill file with
gerbonara and pygerber, and both KiCad files with kiutils and sexpdata (install them in a virtual
environment). On what kiutils read it also checks the fields the KiCad file format documentation
lists: footprint `tstamp`, `path` (linked to the schematic symbol) and `attr`; pad net, `tstamp`,
`pinfunction` and `pintype`; identifiers on every graphic item, track, via and zone; zone fields;
plot settings; symbol property ids. `python bench/kicad_check.py` (needs KiCad) builds every example and has KiCad itself load and check
it; the result is [bench/kicad.md](bench/kicad.md). The first run of that check found what the
parsers could not: two pins of a symbol at one position, net names that differed between schematic
and board, a push-button pad left to the connection inside the switch, designators printed over
pads. All of it is fixed, and the script also damages copies of one example in five ways to show
that KiCad objects to each. `cargo test` covers the language, ERC, placement rules,
routing and DRC of every example, the schematic drawing check, determinism, every output format
and the simulator.

## What it does not do yet

- **Two copper layers only**, one board outline (rectangle with rounded corners), parts on the
  top side only.
- **The router is a grid router** (0.1 mm) with rip-up and retry; it finishes the examples, but
  dense boards may need a larger outline, `place` hints or a human. It does not do differential
  pairs, length matching or impedance control.
- **Placement is greedy**: support parts go next to the pin they serve and connectors to an edge,
  the rest is placed near what it connects to and packed; it is not an optimiser. `place`
  statements override it.
- **Schematics are readable, not hand-drawn**: the drawing check keeps text, symbols and wires
  apart, but wires still cross each other on the bigger examples, and long connections become
  net labels.
- **KiCad files** are written in the KiCad 7 format (board version 20221018, schematic 20230121)
  and were opened in one version, KiCad 10.0.8 on Windows, which converts them when it saves;
  KiCad 7, 8 and 9 were not tried. Zones are written unfilled (press B in KiCad; its rule check
  refills them itself). The schematic is for hand-off, not for reading: generic box symbols with a
  net label on every pin, no wires. A reference designator that has no clear place on the
  silkscreen is left off it and stays on the fabrication layer (none of 109 on the examples).
  `tinyeda export --format kicad_pcb` writes the board alone; without the library files that
  `build` puts next to it, KiCad warns that it cannot find the `tinyeda` library.
- **No KiCad netlist or schematic import** yet.
- **Simulation** is DC operating point, transient and small-signal AC (no noise or distortion),
  with simple models; MCUs, crystals and connectors are left out of the simulation.
- **Pick-and-place rotations** are relative to tinyeda's own footprint drawings (see
  [Pick-and-place convention](#pick-and-place-convention)); assembly houses use their own zero
  orientations, so check them in the assembler's preview.
- The part library is small (27 types); anything else is a one-line `IC(...)`.
- The SPICE export has not been run through ngspice in this project's tests (ngspice was not
  available); the built-in simulator is what is tested.

## Building from source

```sh
cargo build --release          # target/release/tinyeda
cargo test --release
tools/build-wasm.sh            # npm/tinyeda.wasm
cd npm && npm test
```

See [CONTRIBUTING.md](CONTRIBUTING.md).

## Licence

Apache-2.0, see [LICENSE](LICENSE). Copies you pass on, changed or not, keep the [NOTICE](NOTICE) file,
which names the author and holds the acknowledgement of the Hershey Roman Simplex stroke font that
all text is drawn with.
