# tinyeda (npm)

WebAssembly build of [tinyeda](https://github.com/OuterSpacee/tinyeda), a tiny headless
electronics design engine: circuit script to electrical rule check, schematic, simulation, routed
2-layer board with DRC, Gerber X2, Excellon, BOM, pick-and-place, KiCad and SPICE files.

No dependencies, no install scripts, no native code: a WebAssembly module and a small wrapper.
The output is byte-identical to the native binary.

## CLI

```sh
npx tinyeda spec                              # the language, under 600 tokens
npx tinyeda check design.eda                  # ERC with file:line:col and a fix per finding
npx tinyeda board design.eda -o board.png     # place, route, DRC, draw
npx tinyeda build design.eda -o out           # Gerbers, drill, BOM, PnP, KiCad, SPICE, drawings
npx tinyeda mcp                               # MCP server on stdio (5 tools)
```

## API

```js
const fs = require('fs');
const te = require('tinyeda');

const src = fs.readFileSync('design.eda', 'utf8');
const c = te.check(src);            // { ok, parts, nets, diagnostics: [{ severity, code, line, col, message, fix }] }
const svg = te.boardSvg(src);       // routed board as SVG text
const sch = te.schematicSvg(src);   // schematic as SVG text
const sim = te.simulate(src);       // { code, stdout, stderr }
const b = te.build(src, 'out', 'myboard');
for (const f of b.files) {          // nothing is written for you
  fs.mkdirSync(require('path').dirname(f.path), { recursive: true });
  fs.writeFileSync(f.path, f.data);
}

// any CLI command, with input files passed by name:
te.run(['drc', 'x.eda', '--json'], { 'x.eda': src });
```

Boards from an automatic flow need human review before you order them.

Apache-2.0 licence; see LICENSE. Text rendering uses the Hershey Roman Simplex font; see NOTICE.
