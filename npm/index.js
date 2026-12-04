'use strict';
// tinyeda for Node: loads the WebAssembly module and exposes the CLI and MCP entry points.
// The module does no I/O: input files are passed in, output files come back as Buffers.

const fs = require('fs');
const path = require('path');

let wasm = null;

function exports_() {
  if (!wasm) {
    const bytes = fs.readFileSync(path.join(__dirname, 'tinyeda.wasm'));
    wasm = new WebAssembly.Instance(new WebAssembly.Module(bytes), {}).exports;
  }
  return wasm;
}

function call(fn, request) {
  const w = exports_();
  const input = Buffer.from(JSON.stringify(request), 'utf8');
  const ptr = w.te_alloc(input.length);
  new Uint8Array(w.memory.buffer, ptr, input.length).set(input);
  let reply;
  try {
    const len = w[fn](ptr, input.length);
    const out = new Uint8Array(w.memory.buffer, w.te_out_ptr(), len);
    reply = JSON.parse(Buffer.from(out).toString('utf8'));
  } finally {
    w.te_free(ptr, input.length);
  }
  reply.files = (reply.files || []).map((f) => ({ path: f.path, data: Buffer.from(f.base64, 'base64') }));
  return reply;
}

/**
 * Run a tinyeda command, exactly like the native binary.
 * @param {string[]} args e.g. ['board', 'blinky.eda', '-o', 'board.svg']
 * @param {Object<string,string>} files input files by the name used in args
 * @returns {{code:number, stdout:string, stderr:string, files:{path:string, data:Buffer}[]}}
 */
function run(args, files = {}) {
  return call('te_run', { args, files });
}

/** Handle one MCP JSON-RPC message; returns {line, files}. `line` is null for notifications. */
function mcpMessage(line, files = {}) {
  return call('te_mcp', { line, files });
}

const NAME = 'design.eda';
function withSource(args, source) {
  return run(args, { [NAME]: source });
}
function fileText(r, name) {
  const f = r.files.find((x) => x.path === name);
  return f ? f.data.toString('utf8') : null;
}

module.exports = {
  run,
  mcpMessage,
  /** The compact language reference (under 600 tokens). */
  spec: () => run(['spec']).stdout,
  /** ERC: {ok, parts, nets, diagnostics:[{severity, code, line, col, message, fix}]} */
  check: (source) => JSON.parse(withSource(['check', NAME, '--json'], source).stdout),
  /** Schematic SVG text (null on errors; see run() for the messages). */
  schematicSvg: (source) => fileText(withSource(['schematic', NAME, '-o', 's.svg'], source), 's.svg'),
  /** Placed and routed board SVG text. */
  boardSvg: (source) => fileText(withSource(['board', NAME, '-o', 'b.svg'], source), 'b.svg'),
  /** Simulation report text for the script's `sim` statement. */
  simulate: (source) => withSource(['sim', NAME], source),
  /** All outputs (Gerbers, drill, BOM, PnP, KiCad, SPICE, drawings) as {path, data} under dir. */
  build: (source, dir = 'build', name = 'design') => withSource(['build', NAME, '-o', dir, '--name', name], source),
};
