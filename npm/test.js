'use strict';
// Smoke test of the WebAssembly build: run with `npm test` after tools/build-wasm.sh.
const assert = require('assert');
const fs = require('fs');
const path = require('path');
const te = require('./index.js');

const src = fs.readFileSync(path.join(__dirname, '..', 'examples', '555-blinker.eda'), 'utf8');

assert.ok(te.spec().includes('TINYEDA SCRIPT'));
const c = te.check(src);
assert.strictEqual(c.ok, true);
const bad = te.check('R1 = R(10k)\nR1.1 ~ X\nQ9.B ~ Y\n');
assert.strictEqual(bad.ok, false);
assert.ok(bad.errors.length > 0 && bad.errors[0].line === 3, JSON.stringify(bad));
assert.ok(te.schematicSvg(src).startsWith('<svg'));
assert.ok(te.boardSvg(src).includes('</svg>'));
const sim = te.simulate(src);
assert.strictEqual(sim.code, 0, sim.stderr);
assert.ok(sim.stdout.includes('V(OUT)'));
const b = te.build(src, 'out', 'blinker');
assert.strictEqual(b.code, 0, b.stderr);
const names = b.files.map((f) => f.path);
for (const n of ['out/gerber/blinker-F_Cu.gbr', 'out/gerber/blinker-PTH.drl', 'out/blinker.kicad_pcb', 'out/blinker-bom.csv', 'out/blinker-board.png']) {
  assert.ok(names.includes(n), n);
}
const png = b.files.find((f) => f.path === 'out/blinker-board.png').data;
assert.strictEqual(png.slice(1, 4).toString(), 'PNG');
const init = JSON.parse(te.mcpMessage('{"jsonrpc":"2.0","id":1,"method":"tools/list"}').line);
assert.strictEqual(init.result.tools.length, 5);
console.log('ok: spec, check, schematic, board, simulate, build (' + b.files.length + ' files), mcp');
